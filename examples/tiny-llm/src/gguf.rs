//! Minimal, zero-dependency, endian-safe GGUF v2/v3 reader + optimized Q8_0 matmul.
//!
//! PPU optimizations:
//! - `Q8_0` weights are split at load time into 16-byte-aligned `Block32([i8; 32])`
//!   and pre-decoded `Vec<f32>` scales (no `f16_to_f32` in the hot loop).
//! - On `powerpc64` with `+altivec`, `dot_q8_row` uses AltiVec `lvx` + `vupkhsb` /
//!   `vupklsb` + `vmsumshm` + `vsumsws` and `dcbt` cache prefetching.
//! - A persistent `MatmulPool` keeps worker threads alive across all matmuls,
//!   eliminating ~211 `sys_ppu_thread_create`/`join` syscalls per token.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;

pub const Q8_0_BLOCK_SIZE: usize = 32;
pub const Q8_0_BLOCK_BYTES: usize = 34; // 2-byte f16 scale + 32 i8 weights

/// 16-byte-aligned 32-element `i8` block for AltiVec `lvx` loads.
#[repr(C, align(16))]
#[derive(Clone, Copy)]
pub struct Block32(pub [i8; Q8_0_BLOCK_SIZE]);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GgmlType {
    F32 = 0,
    F16 = 1,
    Q8_0 = 8,
}

impl GgmlType {
    fn from_u32(v: u32) -> io::Result<Self> {
        match v {
            0 => Ok(Self::F32),
            1 => Ok(Self::F16),
            8 => Ok(Self::Q8_0),
            other => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!("unsupported GGML tensor type {other} (use a Q8_0 / F16 / F32 GGUF)"),
            )),
        }
    }
}

/// Converts an IEEE 754 binary16 bit pattern to `f32`.
#[inline]
pub const fn f16_to_f32(bits: u16) -> f32 {
    let sign = ((bits & 0x8000) as u32) << 16;
    let exp = ((bits >> 10) & 0x1f) as u32;
    let mant = (bits & 0x03ff) as u32;

    if exp == 0 {
        if mant == 0 {
            f32::from_bits(sign)
        } else {
            let mut m = mant;
            let mut e: i32 = -14;
            while (m & 0x0400) == 0 {
                m <<= 1;
                e -= 1;
            }
            m &= 0x03ff;
            f32::from_bits(sign | (((e + 127) as u32) << 23) | (m << 13))
        }
    } else if exp == 31 {
        f32::from_bits(sign | 0x7f80_0000 | (mant << 13))
    } else {
        f32::from_bits(sign | ((exp + 112) << 23) | (mant << 13))
    }
}

/// A 2D weight matrix stored either as `f32` or pre-unpacked `Q8_0` blocks.
pub enum WeightMatrix {
    F32(Vec<f32>),
    Q8_0 {
        quants: Vec<Block32>,
        scales: Vec<f32>,
    },
}

impl WeightMatrix {
    /// Copies row `row_idx` (length `dim`) as `f32` into `out` (used for token embeddings).
    pub fn copy_row_f32(&self, row_idx: usize, dim: usize, out: &mut [f32]) {
        match self {
            Self::F32(data) => {
                out.copy_from_slice(&data[row_idx * dim..(row_idx + 1) * dim]);
            }
            Self::Q8_0 { quants, scales } => {
                let bpr = dim / Q8_0_BLOCK_SIZE;
                let base = row_idx * bpr;
                for b in 0..bpr {
                    let s = scales[base + b];
                    let q = &quants[base + b].0;
                    let dst = &mut out[b * Q8_0_BLOCK_SIZE..(b + 1) * Q8_0_BLOCK_SIZE];
                    for i in 0..Q8_0_BLOCK_SIZE {
                        dst[i] = q[i] as f32 * s;
                    }
                }
            }
        }
    }
}

/// Reusable scratch buffers for `Q8_0` activation quantization (zero allocs per token).
pub struct QuantScratch {
    pub scales: Vec<f32>,
    pub quants: Vec<Block32>,
}

impl QuantScratch {
    pub fn new(max_len: usize) -> Self {
        let blocks = max_len.div_ceil(Q8_0_BLOCK_SIZE);
        Self {
            // Extra 4 floats of padding so 16-byte-aligned SPU MFC DMA reads stay in-bounds.
            scales: vec![0.0; blocks + 4],
            quants: vec![Block32([0; Q8_0_BLOCK_SIZE]); blocks],
        }
    }

    #[inline]
    pub fn quantize(&mut self, x: &[f32]) -> usize {
        let n_blocks = x.len() / Q8_0_BLOCK_SIZE;
        for (b, blk) in x.as_chunks::<Q8_0_BLOCK_SIZE>().0.iter().enumerate() {
            let mut amax = 0.0_f32;
            for &v in blk {
                let a = v.abs();
                if a > amax {
                    amax = a;
                }
            }
            let d = amax / 127.0;
            let inv_d = if d > 0.0 { 1.0 / d } else { 0.0 };
            self.scales[b] = d;
            let dst = &mut self.quants[b].0;
            for i in 0..Q8_0_BLOCK_SIZE {
                dst[i] = (blk[i] * inv_d).round().clamp(-127.0, 127.0) as i8;
            }
        }
        n_blocks
    }
}

#[inline]
pub fn dot_f32(w_row: &[f32], x: &[f32]) -> f32 {
    let mut s0 = 0.0_f32;
    let mut s1 = 0.0_f32;
    let mut s2 = 0.0_f32;
    let mut s3 = 0.0_f32;
    let chunks = x.len() / 4;
    for i in 0..chunks {
        let base = i * 4;
        s0 = w_row[base].mul_add(x[base], s0);
        s1 = w_row[base + 1].mul_add(x[base + 1], s1);
        s2 = w_row[base + 2].mul_add(x[base + 2], s2);
        s3 = w_row[base + 3].mul_add(x[base + 3], s3);
    }
    let mut sum = (s0 + s1) + (s2 + s3);
    for i in (chunks * 4)..x.len() {
        sum = w_row[i].mul_add(x[i], sum);
    }
    sum
}

/// AltiVec-accelerated 32-element `i8 · i8` dot product on PlayStation 3 Cell PPU.
#[cfg(all(target_arch = "powerpc64", target_feature = "altivec"))]
#[inline]
fn dot_block32_i8(w: &Block32, x: &Block32) -> i32 {
    #[repr(C, align(16))]
    struct AlignedOut([i32; 4]);
    let mut out = AlignedOut([0; 4]);
    unsafe {
        core::arch::asm!(
            "li {off}, 16",
            "vxor {acc}, {acc}, {acc}",
            // First 16 bytes
            "lvx {vw}, 0, {wp}",
            "lvx {vx}, 0, {xp}",
            "vupkhsb {w16}, {vw}",
            "vupkhsb {x16}, {vx}",
            "vmsumshm {acc}, {w16}, {x16}, {acc}",
            "vupklsb {w16}, {vw}",
            "vupklsb {x16}, {vx}",
            "vmsumshm {acc}, {w16}, {x16}, {acc}",
            // Second 16 bytes
            "lvx {vw}, {off}, {wp}",
            "lvx {vx}, {off}, {xp}",
            "vupkhsb {w16}, {vw}",
            "vupkhsb {x16}, {vx}",
            "vmsumshm {acc}, {w16}, {x16}, {acc}",
            "vupklsb {w16}, {vw}",
            "vupklsb {x16}, {vx}",
            "vmsumshm {acc}, {w16}, {x16}, {acc}",
            // Horizontal sum of 4 x i32 into lane 3 (big-endian rightmost word)
            "vxor {zero}, {zero}, {zero}",
            "vsumsws {acc}, {acc}, {zero}",
            "stvx {acc}, 0, {outp}",
            wp = in(reg) w.0.as_ptr(),
            xp = in(reg) x.0.as_ptr(),
            outp = in(reg) out.0.as_mut_ptr(),
            off = out(reg) _,
            acc = out(vreg) _,
            zero = out(vreg) _,
            vw = out(vreg) _,
            vx = out(vreg) _,
            w16 = out(vreg) _,
            x16 = out(vreg) _,
            options(nostack, preserves_flags),
        );
    }
    out.0[3]
}

#[cfg(not(all(target_arch = "powerpc64", target_feature = "altivec")))]
#[inline]
const fn dot_block32_i8(w: &Block32, x: &Block32) -> i32 {
    let wq = &w.0;
    let xq = &x.0;
    let mut acc0: i32 = 0;
    let mut acc1: i32 = 0;
    let mut acc2: i32 = 0;
    let mut acc3: i32 = 0;
    let mut i = 0;
    while i < Q8_0_BLOCK_SIZE {
        acc0 += wq[i] as i32 * xq[i] as i32;
        acc1 += wq[i + 1] as i32 * xq[i + 1] as i32;
        acc2 += wq[i + 2] as i32 * xq[i + 2] as i32;
        acc3 += wq[i + 3] as i32 * xq[i + 3] as i32;
        i += 4;
    }
    (acc0 + acc1) + (acc2 + acc3)
}

#[inline]
const fn prefetch_block(ptr: *const Block32) {
    #[cfg(target_arch = "powerpc64")]
    unsafe {
        core::arch::asm!(
            "dcbt 0, {p}",
            p = in(reg) ptr,
            options(nostack, preserves_flags),
        );
    }
    #[cfg(not(target_arch = "powerpc64"))]
    let _ = ptr;
}

#[inline]
pub fn dot_q8_row(w_q: &[Block32], w_s: &[f32], x_q: &[Block32], x_s: &[f32]) -> f32 {
    let n_blocks = x_s.len();
    let mut sum = 0.0_f32;
    for b in 0..n_blocks {
        // Prefetch 8 blocks (256 bytes = 2 Cell L2 cache lines) ahead
        if b + 8 < n_blocks {
            prefetch_block(w_q.as_ptr().wrapping_add(b + 8));
        }
        let acc = dot_block32_i8(&w_q[b], &x_q[b]);
        sum = (acc as f32).mul_add(w_s[b] * x_s[b], sum);
    }
    sum
}

// ---------------------------------------------------------------------------
// Persistent worker thread pool (zero thread spawns during inference)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum JobKind {
    F32 {
        out: *mut f32,
        x: *const f32,
        w: *const f32,
        n: usize,
        d: usize,
    },
    Q8 {
        out: *mut f32,
        x_q: *const Block32,
        x_s: *const f32,
        w_q: *const Block32,
        w_s: *const f32,
        bpr: usize,
        d: usize,
    },
}

// SAFETY: pointers in `JobKind` remain valid until all workers signal completion
// on `done_workers` before `MatmulPool::matmul` returns.
unsafe impl Send for JobKind {}
unsafe impl Sync for JobKind {}

struct PoolShared {
    lock: Mutex<(usize, Option<JobKind>)>, // (generation, active_job)
    cv: Condvar,
    done_workers: AtomicUsize,
    shutdown: AtomicBool,
    n_threads: usize,
}

pub struct MatmulPool {
    shared: Arc<PoolShared>,
    handles: Vec<thread::JoinHandle<()>>,
    #[cfg(target_os = "ps3")]
    spu: Option<crate::spu_matmul::SpuMatmulEngine>,
}

impl MatmulPool {
    pub fn new(n_threads: usize) -> Self {
        let n_threads = n_threads.max(1);
        let shared = Arc::new(PoolShared {
            lock: Mutex::new((0, None)),
            cv: Condvar::new(),
            done_workers: AtomicUsize::new(0),
            shutdown: AtomicBool::new(false),
            n_threads,
        });

        let mut handles = Vec::with_capacity(n_threads - 1);
        for tid in 1..n_threads {
            let shared = Arc::clone(&shared);
            handles.push(thread::spawn(move || {
                let mut seen_gen = 0usize;
                loop {
                    let job = {
                        let mut guard = shared.lock.lock().unwrap();
                        while guard.0 == seen_gen && !shared.shutdown.load(Ordering::Acquire) {
                            guard = shared.cv.wait(guard).unwrap();
                        }
                        if shared.shutdown.load(Ordering::Acquire) {
                            return;
                        }
                        seen_gen = guard.0;
                        guard.1.unwrap()
                    };
                    run_slice(job, tid, shared.n_threads);
                    shared.done_workers.fetch_add(1, Ordering::Release);
                }
            }));
        }

        #[cfg(target_os = "ps3")]
        let spu = crate::spu_matmul::SpuMatmulEngine::try_new(5);

        Self {
            shared,
            handles,
            #[cfg(target_os = "ps3")]
            spu,
        }
    }

    pub fn backend_label(&self) -> String {
        #[cfg(target_os = "ps3")]
        if let Some(ref spu) = self.spu {
            return format!("{} PS3 Cell SPUs", spu.num_spus());
        }
        format!("PS3 Cell PPU ({} threads)", self.shared.n_threads)
    }

    pub fn matmul(
        &self,
        xout: &mut [f32],
        x: &[f32],
        w: &WeightMatrix,
        n: usize,
        scratch: &mut QuantScratch,
    ) {
        let d = xout.len();

        #[cfg(target_os = "ps3")]
        if let Some(ref spu) = self.spu {
            if d >= 64 {
                match w {
                    WeightMatrix::F32(data) => {
                        if spu.matmul_f32(xout, x, data, n) {
                            return;
                        }
                    }
                    WeightMatrix::Q8_0 { quants, scales } => {
                        let bpr = scratch.quantize(x);
                        if spu.matmul_q8(
                            xout,
                            &scratch.quants[..bpr],
                            &scratch.scales[..bpr],
                            quants,
                            scales,
                            bpr,
                        ) {
                            return;
                        }
                    }
                }
            }
        }

        let job = match w {
            WeightMatrix::F32(data) => JobKind::F32 {
                out: xout.as_mut_ptr(),
                x: x.as_ptr(),
                w: data.as_ptr(),
                n,
                d,
            },
            WeightMatrix::Q8_0 { quants, scales } => {
                let bpr = scratch.quantize(x);
                JobKind::Q8 {
                    out: xout.as_mut_ptr(),
                    x_q: scratch.quants.as_ptr(),
                    x_s: scratch.scales.as_ptr(),
                    w_q: quants.as_ptr(),
                    w_s: scales.as_ptr(),
                    bpr,
                    d,
                }
            }
        };

        let n_workers = self.shared.n_threads - 1;
        if n_workers == 0 || d < 128 {
            run_slice(job, 0, 1);
            return;
        }

        self.shared.done_workers.store(0, Ordering::Relaxed);
        {
            let mut guard = self.shared.lock.lock().unwrap();
            guard.0 = guard.0.wrapping_add(1);
            guard.1 = Some(job);
            self.shared.cv.notify_all();
        }

        // Main thread computes slice 0 while workers compute slices 1..n_threads
        run_slice(job, 0, self.shared.n_threads);

        while self.shared.done_workers.load(Ordering::Acquire) < n_workers {
            thread::yield_now();
        }
    }
}

impl Drop for MatmulPool {
    fn drop(&mut self) {
        self.shared.shutdown.store(true, Ordering::Release);
        {
            let _guard = self.shared.lock.lock().unwrap();
            self.shared.cv.notify_all();
        }
        for h in self.handles.drain(..) {
            let _ = h.join();
        }
    }
}

#[inline]
fn run_slice(job: JobKind, tid: usize, n_threads: usize) {
    match job {
        JobKind::F32 { out, x, w, n, d } => {
            let chunk = d.div_ceil(n_threads);
            let start = tid * chunk;
            let end = (start + chunk).min(d);
            if start >= end {
                return;
            }
            unsafe {
                let x_slice = core::slice::from_raw_parts(x, n);
                for row in start..end {
                    let w_row = core::slice::from_raw_parts(w.add(row * n), n);
                    *out.add(row) = dot_f32(w_row, x_slice);
                }
            }
        }
        JobKind::Q8 { out, x_q, x_s, w_q, w_s, bpr, d } => {
            let chunk = d.div_ceil(n_threads);
            let start = tid * chunk;
            let end = (start + chunk).min(d);
            if start >= end {
                return;
            }
            unsafe {
                let xq = core::slice::from_raw_parts(x_q, bpr);
                let xs = core::slice::from_raw_parts(x_s, bpr);
                for row in start..end {
                    let base = row * bpr;
                    let wq = core::slice::from_raw_parts(w_q.add(base), bpr);
                    let ws = core::slice::from_raw_parts(w_s.add(base), bpr);
                    *out.add(row) = dot_q8_row(wq, ws, xq, xs);
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// GGUF v2/v3 parser
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub enum MetadataValue {
    U32(u32),
    I32(i32),
    F32(f32),
    U64(u64),
    StringArray(Vec<String>),
    Other,
}

impl MetadataValue {
    pub fn as_usize(&self) -> Option<usize> {
        match *self {
            Self::U32(v) => Some(v as usize),
            Self::I32(v) if v >= 0 => Some(v as usize),
            Self::U64(v) => usize::try_from(v).ok(),
            _ => None,
        }
    }

    pub const fn as_f32(&self) -> Option<f32> {
        match *self {
            Self::F32(v) => Some(v),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct TensorInfo {
    pub dims: Vec<u64>,
    pub ty: GgmlType,
    pub offset: u64,
}

impl TensorInfo {
    pub fn num_elements(&self) -> usize {
        self.dims.iter().product::<u64>() as usize
    }
}

pub struct GgufFile {
    reader: BufReader<File>,
    pub metadata: HashMap<String, MetadataValue>,
    pub tensors: HashMap<String, TensorInfo>,
    data_offset: u64,
}

fn read_u8(r: &mut impl Read) -> io::Result<u8> {
    let mut b = [0u8; 1];
    r.read_exact(&mut b)?;
    Ok(b[0])
}
fn read_u16_le(r: &mut impl Read) -> io::Result<u16> {
    let mut b = [0u8; 2];
    r.read_exact(&mut b)?;
    Ok(u16::from_le_bytes(b))
}
fn read_u32_le(r: &mut impl Read) -> io::Result<u32> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b)?;
    Ok(u32::from_le_bytes(b))
}
fn read_i32_le(r: &mut impl Read) -> io::Result<i32> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b)?;
    Ok(i32::from_le_bytes(b))
}
fn read_u64_le(r: &mut impl Read) -> io::Result<u64> {
    let mut b = [0u8; 8];
    r.read_exact(&mut b)?;
    Ok(u64::from_le_bytes(b))
}
fn read_f32_le(r: &mut impl Read) -> io::Result<f32> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b)?;
    Ok(f32::from_le_bytes(b))
}
fn read_string(r: &mut impl Read) -> io::Result<String> {
    let len = read_u64_le(r)? as usize;
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf)?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

fn skip_bytes(r: &mut impl Read, mut n: usize) -> io::Result<()> {
    let mut tmp = [0u8; 4096];
    while n > 0 {
        let k = n.min(tmp.len());
        r.read_exact(&mut tmp[..k])?;
        n -= k;
    }
    Ok(())
}

fn read_meta_value(r: &mut impl Read, vtype: u32, keep_strings: bool) -> io::Result<MetadataValue> {
    match vtype {
        0 | 1 | 7 => {
            let _ = read_u8(r)?;
            Ok(MetadataValue::Other)
        }
        2 | 3 => {
            let _ = read_u16_le(r)?;
            Ok(MetadataValue::Other)
        }
        4 => Ok(MetadataValue::U32(read_u32_le(r)?)),
        5 => Ok(MetadataValue::I32(read_i32_le(r)?)),
        6 => Ok(MetadataValue::F32(read_f32_le(r)?)),
        8 => {
            let _ = read_string(r)?;
            Ok(MetadataValue::Other)
        }
        9 => {
            let elem_type = read_u32_le(r)?;
            let count = read_u64_le(r)? as usize;
            if elem_type == 8 && keep_strings {
                let mut arr = Vec::with_capacity(count);
                for _ in 0..count {
                    arr.push(read_string(r)?);
                }
                Ok(MetadataValue::StringArray(arr))
            } else {
                match elem_type {
                    0 | 1 | 7 => skip_bytes(r, count)?,
                    2 | 3 => skip_bytes(r, count * 2)?,
                    4..=6 => skip_bytes(r, count * 4)?,
                    10..=12 => skip_bytes(r, count * 8)?,
                    8 => {
                        for _ in 0..count {
                            let len = read_u64_le(r)? as usize;
                            skip_bytes(r, len)?;
                        }
                    }
                    _ => {
                        for _ in 0..count {
                            let _ = read_meta_value(r, elem_type, false)?;
                        }
                    }
                }
                Ok(MetadataValue::Other)
            }
        }
        10 => Ok(MetadataValue::U64(read_u64_le(r)?)),
        11 | 12 => {
            let _ = read_u64_le(r)?;
            Ok(MetadataValue::Other)
        }
        other => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("unknown GGUF metadata type {other}"),
        )),
    }
}

impl GgufFile {
    pub fn open(path: &Path) -> io::Result<Self> {
        let mut r = BufReader::with_capacity(256 * 1024, File::open(path)?);
        let mut magic = [0u8; 4];
        r.read_exact(&mut magic)?;
        if &magic != b"GGUF" {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "not a GGUF file"));
        }
        let version = read_u32_le(&mut r)?;
        if version != 2 && version != 3 {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!("unsupported GGUF version {version}"),
            ));
        }

        let tensor_count = read_u64_le(&mut r)? as usize;
        let kv_count = read_u64_le(&mut r)? as usize;

        let mut metadata = HashMap::new();
        for _ in 0..kv_count {
            let key = read_string(&mut r)?;
            let vtype = read_u32_le(&mut r)?;
            let keep = key == "tokenizer.ggml.tokens" || key == "tokenizer.ggml.merges";
            let val = read_meta_value(&mut r, vtype, keep)?;
            if !matches!(val, MetadataValue::Other) {
                metadata.insert(key, val);
            }
        }

        let mut tensors = HashMap::with_capacity(tensor_count);
        for _ in 0..tensor_count {
            let name = read_string(&mut r)?;
            let n_dims = read_u32_le(&mut r)? as usize;
            let mut dims = Vec::with_capacity(n_dims);
            for _ in 0..n_dims {
                dims.push(read_u64_le(&mut r)?);
            }
            let ty = GgmlType::from_u32(read_u32_le(&mut r)?)?;
            let offset = read_u64_le(&mut r)?;
            tensors.insert(name, TensorInfo { dims, ty, offset });
        }

        let alignment = metadata
            .get("general.alignment")
            .and_then(|v| v.as_usize())
            .unwrap_or(32) as u64;
        let pos = r.stream_position()?;
        let data_offset = pos.div_ceil(alignment) * alignment;

        Ok(Self { reader: r, metadata, tensors, data_offset })
    }

    pub fn load_f32(&mut self, name: &str) -> io::Result<Vec<f32>> {
        let info = self
            .tensors
            .get(name)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("missing {name}")))?
            .clone();
        let n = info.num_elements();
        self.reader.seek(SeekFrom::Start(self.data_offset + info.offset))?;
        match info.ty {
            GgmlType::F32 => {
                let mut raw = vec![0u8; n * 4];
                self.reader.read_exact(&mut raw)?;
                let mut out = Vec::with_capacity(n);
                for c in raw.as_chunks::<4>().0 {
                    out.push(f32::from_le_bytes([c[0], c[1], c[2], c[3]]));
                }
                Ok(out)
            }
            GgmlType::F16 => {
                let mut raw = vec![0u8; n * 2];
                self.reader.read_exact(&mut raw)?;
                let mut out = Vec::with_capacity(n);
                for c in raw.as_chunks::<2>().0 {
                    out.push(f16_to_f32(u16::from_le_bytes([c[0], c[1]])));
                }
                Ok(out)
            }
            GgmlType::Q8_0 => {
                let blocks = n / Q8_0_BLOCK_SIZE;
                let mut out = Vec::with_capacity(n);
                let mut blk = [0u8; Q8_0_BLOCK_BYTES];
                for _ in 0..blocks {
                    self.reader.read_exact(&mut blk)?;
                    let scale = f16_to_f32(u16::from_le_bytes([blk[0], blk[1]]));
                    for &q in &blk[2..] {
                        out.push((q as i8) as f32 * scale);
                    }
                }
                Ok(out)
            }
        }
    }

    /// Loads a 2D weight matrix; for `Q8_0`, streams blocks directly into
    /// 16-byte-aligned `Block32` quants + pre-decoded `f32` scales.
    pub fn load_matrix(&mut self, name: &str) -> io::Result<WeightMatrix> {
        let info = self
            .tensors
            .get(name)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("missing {name}")))?
            .clone();
        let n = info.num_elements();
        self.reader.seek(SeekFrom::Start(self.data_offset + info.offset))?;
        match info.ty {
            GgmlType::Q8_0 => {
                let blocks = n / Q8_0_BLOCK_SIZE;
                let mut quants = Vec::with_capacity(blocks);
                let mut scales = Vec::with_capacity(blocks);
                let mut blk = [0u8; Q8_0_BLOCK_BYTES];
                for _ in 0..blocks {
                    self.reader.read_exact(&mut blk)?;
                    scales.push(f16_to_f32(u16::from_le_bytes([blk[0], blk[1]])));
                    let mut arr = [0i8; Q8_0_BLOCK_SIZE];
                    for i in 0..Q8_0_BLOCK_SIZE {
                        arr[i] = blk[2 + i] as i8;
                    }
                    quants.push(Block32(arr));
                }
                Ok(WeightMatrix::Q8_0 { quants, scales })
            }
            GgmlType::F32 | GgmlType::F16 => Ok(WeightMatrix::F32(self.load_f32(name)?)),
        }
    }
}
