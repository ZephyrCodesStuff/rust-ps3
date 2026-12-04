//! Pure-Rust `std` Llama / SmolLM2 inference engine for PlayStation 3.
//!
//! Supports:
//! - **GGUF (`Q8_0` / `F16` / `F32`)** — e.g. `SmolLM2-135M-Instruct-Q8_0.gguf` (~138 MB,
//!   single self-contained file with ChatML instruction following!)
//! - **`llama2.c` `.bin`** — e.g. `stories15M.bin` / `stories42M.bin` + `tokenizer.bin`

mod gguf;
#[cfg(target_os = "ps3")]
mod spu_matmul;
mod tokenizer;

use std::fs::File;
use std::io::{self, BufReader, Read};
use std::path::Path;
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::Instant;

use gguf::{dot_f32, GgufFile, MatmulPool, MetadataValue, QuantScratch, WeightMatrix};
use tiny_http::{Header, Response, Server, StatusCode};
use tokenizer::{Gpt2Tokenizer, Llama2Tokenizer, Tokenizer};

/// Cap KV cache sequence length so SmolLM2-135M (~138 MB Q8_0 weights) fits
/// comfortably in PS3's ~213 MiB usable XDR RAM.
const MAX_SEQ_LEN: usize = 512;

// ---------------------------------------------------------------------------
// Model configuration & weights
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
struct Config {
    dim: usize,
    hidden_dim: usize,
    n_layers: usize,
    n_heads: usize,
    n_kv_heads: usize,
    vocab_size: usize,
    seq_len: usize,
    rope_theta: f32,
    rms_eps: f32,
}

struct LayerWeights {
    rms_att: Vec<f32>,
    wq: WeightMatrix,
    wk: WeightMatrix,
    wv: WeightMatrix,
    wo: WeightMatrix,
    rms_ffn: Vec<f32>,
    w1: WeightMatrix, // ffn_gate
    w2: WeightMatrix, // ffn_down
    w3: WeightMatrix, // ffn_up
}

struct Transformer {
    config: Config,
    token_embedding: WeightMatrix,
    layers: Vec<LayerWeights>,
    rms_final: Vec<f32>,
    wcls: Option<WeightMatrix>,
}

impl Transformer {
    fn wcls(&self) -> &WeightMatrix {
        self.wcls.as_ref().unwrap_or(&self.token_embedding)
    }

    fn load_gguf(path: &Path) -> io::Result<(Self, Tokenizer)> {
        let mut f = GgufFile::open(path)?;

        let dim = f
            .metadata
            .get("llama.embedding_length")
            .and_then(|v| v.as_usize())
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing embedding_length"))?;
        let hidden_dim = f
            .metadata
            .get("llama.feed_forward_length")
            .and_then(|v| v.as_usize())
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "missing feed_forward_length")
            })?;
        let n_layers = f
            .metadata
            .get("llama.block_count")
            .and_then(|v| v.as_usize())
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing block_count"))?;
        let n_heads = f
            .metadata
            .get("llama.attention.head_count")
            .and_then(|v| v.as_usize())
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing head_count"))?;
        let n_kv_heads = f
            .metadata
            .get("llama.attention.head_count_kv")
            .and_then(|v| v.as_usize())
            .unwrap_or(n_heads);
        let rope_theta = f
            .metadata
            .get("llama.rope.freq_base")
            .and_then(|v| v.as_f32())
            .unwrap_or(10000.0);
        let rms_eps = f
            .metadata
            .get("llama.attention.layer_norm_rms_epsilon")
            .and_then(|v| v.as_f32())
            .unwrap_or(1e-5);
        let ctx_len = f
            .metadata
            .get("llama.context_length")
            .and_then(|v| v.as_usize())
            .unwrap_or(MAX_SEQ_LEN)
            .min(MAX_SEQ_LEN);

        let tokens = match f.metadata.remove("tokenizer.ggml.tokens") {
            Some(MetadataValue::StringArray(v)) => v,
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "missing tokenizer.ggml.tokens",
                ));
            }
        };
        let merges = match f.metadata.remove("tokenizer.ggml.merges") {
            Some(MetadataValue::StringArray(v)) => v,
            _ => Vec::new(),
        };
        let eos_id = f
            .metadata
            .get("tokenizer.ggml.eos_token_id")
            .and_then(|v| v.as_usize())
            .unwrap_or(2);
        let vocab_size = tokens.len();
        let tok = Tokenizer::Gpt2Bpe(Box::new(Gpt2Tokenizer::from_gguf(tokens, merges, eos_id)));

        let token_embedding = f.load_matrix("token_embd.weight")?;
        let mut layers = Vec::with_capacity(n_layers);
        for l in 0..n_layers {
            layers.push(LayerWeights {
                rms_att: f.load_f32(&format!("blk.{l}.attn_norm.weight"))?,
                wq: f.load_matrix(&format!("blk.{l}.attn_q.weight"))?,
                wk: f.load_matrix(&format!("blk.{l}.attn_k.weight"))?,
                wv: f.load_matrix(&format!("blk.{l}.attn_v.weight"))?,
                wo: f.load_matrix(&format!("blk.{l}.attn_output.weight"))?,
                rms_ffn: f.load_f32(&format!("blk.{l}.ffn_norm.weight"))?,
                w1: f.load_matrix(&format!("blk.{l}.ffn_gate.weight"))?,
                w2: f.load_matrix(&format!("blk.{l}.ffn_down.weight"))?,
                w3: f.load_matrix(&format!("blk.{l}.ffn_up.weight"))?,
            });
        }
        let rms_final = f.load_f32("output_norm.weight")?;
        let wcls = if f.tensors.contains_key("output.weight") {
            Some(f.load_matrix("output.weight")?)
        } else {
            None
        };

        let config = Config {
            dim,
            hidden_dim,
            n_layers,
            n_heads,
            n_kv_heads,
            vocab_size,
            seq_len: ctx_len,
            rope_theta,
            rms_eps,
        };

        Ok((Self { config, token_embedding, layers, rms_final, wcls }, tok))
    }

    fn load_llama2_bin(model_path: &Path, tok_path: &Path) -> io::Result<(Self, Tokenizer)> {
        fn read_i32_le(r: &mut impl Read) -> io::Result<i32> {
            let mut b = [0u8; 4];
            r.read_exact(&mut b)?;
            Ok(i32::from_le_bytes(b))
        }
        fn read_f32_vec(r: &mut impl Read, count: usize) -> io::Result<Vec<f32>> {
            let mut raw = vec![0u8; count * 4];
            r.read_exact(&mut raw)?;
            let mut out = Vec::with_capacity(count);
            for c in raw.as_chunks::<4>().0 {
                out.push(f32::from_le_bytes([c[0], c[1], c[2], c[3]]));
            }
            Ok(out)
        }

        let mut r = BufReader::with_capacity(256 * 1024, File::open(model_path)?);
        let dim = read_i32_le(&mut r)? as usize;
        let hidden_dim = read_i32_le(&mut r)? as usize;
        let n_layers = read_i32_le(&mut r)? as usize;
        let n_heads = read_i32_le(&mut r)? as usize;
        let n_kv_heads = read_i32_le(&mut r)? as usize;
        let raw_vocab = read_i32_le(&mut r)?;
        let shared = raw_vocab > 0;
        let vocab_size = raw_vocab.unsigned_abs() as usize;
        let seq_len = read_i32_le(&mut r)? as usize;

        let head_size = dim / n_heads;
        let kv_dim = n_kv_heads * head_size;

        let emb = WeightMatrix::F32(read_f32_vec(&mut r, vocab_size * dim)?);
        let rms_att_all = read_f32_vec(&mut r, n_layers * dim)?;
        let wq_all = read_f32_vec(&mut r, n_layers * dim * dim)?;
        let wk_all = read_f32_vec(&mut r, n_layers * dim * kv_dim)?;
        let wv_all = read_f32_vec(&mut r, n_layers * dim * kv_dim)?;
        let wo_all = read_f32_vec(&mut r, n_layers * dim * dim)?;
        let rms_ffn_all = read_f32_vec(&mut r, n_layers * dim)?;
        let w1_all = read_f32_vec(&mut r, n_layers * dim * hidden_dim)?;
        let w2_all = read_f32_vec(&mut r, n_layers * hidden_dim * dim)?;
        let w3_all = read_f32_vec(&mut r, n_layers * dim * hidden_dim)?;
        let rms_final = read_f32_vec(&mut r, dim)?;

        // Skip legacy freq_cis_real + freq_cis_imag
        let mut skip = seq_len * head_size * 4;
        let mut scratch = [0u8; 4096];
        while skip > 0 {
            let n = skip.min(scratch.len());
            r.read_exact(&mut scratch[..n])?;
            skip -= n;
        }
        let wcls = if shared { None } else { Some(WeightMatrix::F32(read_f32_vec(&mut r, vocab_size * dim)?)) };

        let mut layers = Vec::with_capacity(n_layers);
        for l in 0..n_layers {
            layers.push(LayerWeights {
                rms_att: rms_att_all[l * dim..(l + 1) * dim].to_vec(),
                wq: WeightMatrix::F32(wq_all[l * dim * dim..(l + 1) * dim * dim].to_vec()),
                wk: WeightMatrix::F32(wk_all[l * dim * kv_dim..(l + 1) * dim * kv_dim].to_vec()),
                wv: WeightMatrix::F32(wv_all[l * dim * kv_dim..(l + 1) * dim * kv_dim].to_vec()),
                wo: WeightMatrix::F32(wo_all[l * dim * dim..(l + 1) * dim * dim].to_vec()),
                rms_ffn: rms_ffn_all[l * dim..(l + 1) * dim].to_vec(),
                w1: WeightMatrix::F32(w1_all[l * dim * hidden_dim..(l + 1) * dim * hidden_dim].to_vec()),
                w2: WeightMatrix::F32(w2_all[l * dim * hidden_dim..(l + 1) * dim * hidden_dim].to_vec()),
                w3: WeightMatrix::F32(w3_all[l * dim * hidden_dim..(l + 1) * dim * hidden_dim].to_vec()),
            });
        }

        let config = Config {
            dim,
            hidden_dim,
            n_layers,
            n_heads,
            n_kv_heads,
            vocab_size,
            seq_len,
            rope_theta: 10000.0,
            rms_eps: 1e-5,
        };
        let tok = Tokenizer::Llama2Bin(Llama2Tokenizer::load(tok_path, vocab_size)?);
        Ok((Self { config, token_embedding: emb, layers, rms_final, wcls }, tok))
    }
}

struct RunState {
    x: Vec<f32>,
    xb: Vec<f32>,
    xb2: Vec<f32>,
    hb: Vec<f32>,
    hb2: Vec<f32>,
    q: Vec<f32>,
    att: Vec<f32>,
    logits: Vec<f32>,
    key_cache: Vec<f32>,
    value_cache: Vec<f32>,
    rope_cos: Vec<f32>,
    rope_sin: Vec<f32>,
    q_scratch: QuantScratch,
}

impl RunState {
    fn new(c: &Config) -> Self {
        let kv_dim = (c.dim * c.n_kv_heads) / c.n_heads;
        let head_size = c.dim / c.n_heads;
        let half_head = head_size / 2;

        // Precompute RoPE cos/sin for all (pos, pair) so forward() does zero powf/cos/sin.
        let mut inv_freq = Vec::with_capacity(half_head);
        for j in 0..half_head {
            inv_freq.push(1.0_f32 / c.rope_theta.powf((2 * j) as f32 / head_size as f32));
        }
        let mut rope_cos = Vec::with_capacity(c.seq_len * half_head);
        let mut rope_sin = Vec::with_capacity(c.seq_len * half_head);
        for pos in 0..c.seq_len {
            let p = pos as f32;
            for &freq in &inv_freq {
                let angle = p * freq;
                rope_cos.push(angle.cos());
                rope_sin.push(angle.sin());
            }
        }

        Self {
            x: vec![0.0; c.dim],
            xb: vec![0.0; c.dim],
            xb2: vec![0.0; c.dim],
            hb: vec![0.0; c.hidden_dim],
            hb2: vec![0.0; c.hidden_dim],
            q: vec![0.0; c.dim],
            att: vec![0.0; c.n_heads * c.seq_len],
            logits: vec![0.0; c.vocab_size],
            key_cache: vec![0.0; c.n_layers * c.seq_len * kv_dim],
            value_cache: vec![0.0; c.n_layers * c.seq_len * kv_dim],
            rope_cos,
            rope_sin,
            q_scratch: QuantScratch::new(c.dim.max(c.hidden_dim)),
        }
    }
}

// ---------------------------------------------------------------------------
// Transformer forward pass
// ---------------------------------------------------------------------------

fn rmsnorm(o: &mut [f32], x: &[f32], weight: &[f32], eps: f32) {
    let mut ss = 0.0_f32;
    for &v in x {
        ss = f32::mul_add(v, v, ss);
    }
    ss /= x.len() as f32;
    ss += eps;
    let inv = 1.0 / ss.sqrt();
    for i in 0..x.len() {
        o[i] = weight[i] * (inv * x[i]);
    }
}

fn softmax(x: &mut [f32]) {
    let mut max_val = x[0];
    for &v in &x[1..] {
        if v > max_val {
            max_val = v;
        }
    }
    let mut sum = 0.0_f32;
    for v in x.iter_mut() {
        *v = (*v - max_val).exp();
        sum += *v;
    }
    let inv = 1.0 / sum;
    for v in x.iter_mut() {
        *v *= inv;
    }
}

fn forward(t: &Transformer, s: &mut RunState, token: usize, pos: usize, pool: &MatmulPool) {
    let c = &t.config;
    let dim = c.dim;
    let kv_dim = (c.dim * c.n_kv_heads) / c.n_heads;
    let kv_mul = c.n_heads / c.n_kv_heads;
    let hidden_dim = c.hidden_dim;
    let head_size = dim / c.n_heads;

    t.token_embedding.copy_row_f32(token, dim, &mut s.x);

    for (l, lw) in t.layers.iter().enumerate() {
        rmsnorm(&mut s.xb, &s.x, &lw.rms_att, c.rms_eps);

        let loff = l * c.seq_len * kv_dim;
        let k_slice = &mut s.key_cache[loff + pos * kv_dim..loff + (pos + 1) * kv_dim];
        let v_slice = &mut s.value_cache[loff + pos * kv_dim..loff + (pos + 1) * kv_dim];

        pool.matmul(&mut s.q, &s.xb, &lw.wq, dim, &mut s.q_scratch);
        pool.matmul(k_slice, &s.xb, &lw.wk, dim, &mut s.q_scratch);
        pool.matmul(v_slice, &s.xb, &lw.wv, dim, &mut s.q_scratch);

        // Interleaved RoPE using precomputed cos/sin table (zero powf/cos/sin per token)
        let half_head = head_size / 2;
        let cos_row = &s.rope_cos[pos * half_head..(pos + 1) * half_head];
        let sin_row = &s.rope_sin[pos * half_head..(pos + 1) * half_head];
        let mut i = 0;
        while i < dim {
            let pair = (i % head_size) >> 1;
            let fcr = cos_row[pair];
            let fci = sin_row[pair];

            let q0 = s.q[i];
            let q1 = s.q[i + 1];
            s.q[i] = q1.mul_add(-fci, q0 * fcr);
            s.q[i + 1] = q1.mul_add(fcr, q0 * fci);

            if i < kv_dim {
                let k0 = k_slice[i];
                let k1 = k_slice[i + 1];
                k_slice[i] = k1.mul_add(-fci, k0 * fcr);
                k_slice[i + 1] = k1.mul_add(fcr, k0 * fci);
            }
            i += 2;
        }

        // Multi-head GQA attention
        let inv_sqrt_hs = 1.0 / (head_size as f32).sqrt();
        for h in 0..c.n_heads {
            let q_head = &s.q[h * head_size..(h + 1) * head_size];
            let att = &mut s.att[h * c.seq_len..h * c.seq_len + pos + 1];
            let kv_head = h / kv_mul;

            for (t_step, att_slot) in att.iter_mut().enumerate() {
                let k_off = loff + t_step * kv_dim + kv_head * head_size;
                let k_head = &s.key_cache[k_off..k_off + head_size];
                *att_slot = dot_f32(q_head, k_head) * inv_sqrt_hs;
            }

            softmax(att);

            let xb_head = &mut s.xb[h * head_size..(h + 1) * head_size];
            xb_head.fill(0.0);
            for (t_step, &a) in att.iter().enumerate() {
                let v_off = loff + t_step * kv_dim + kv_head * head_size;
                let v_head = &s.value_cache[v_off..v_off + head_size];
                for j in 0..head_size {
                    xb_head[j] = f32::mul_add(a, v_head[j], xb_head[j]);
                }
            }
        }

        // Output projection + residual
        pool.matmul(&mut s.xb2, &s.xb, &lw.wo, dim, &mut s.q_scratch);
        for i in 0..dim {
            s.x[i] += s.xb2[i];
        }

        // FFN RMSNorm + SwiGLU
        rmsnorm(&mut s.xb, &s.x, &lw.rms_ffn, c.rms_eps);
        pool.matmul(&mut s.hb, &s.xb, &lw.w1, dim, &mut s.q_scratch);
        pool.matmul(&mut s.hb2, &s.xb, &lw.w3, dim, &mut s.q_scratch);
        for i in 0..hidden_dim {
            let val = s.hb[i];
            let silu = val / (1.0 + (-val).exp());
            s.hb[i] = silu * s.hb2[i];
        }
        pool.matmul(&mut s.xb, &s.hb, &lw.w2, hidden_dim, &mut s.q_scratch);
        for i in 0..dim {
            s.x[i] += s.xb[i];
        }
    }

    rmsnorm(&mut s.xb, &s.x, &t.rms_final, c.rms_eps);
    s.x.copy_from_slice(&s.xb);
    pool.matmul(&mut s.logits, &s.x, t.wcls(), dim, &mut s.q_scratch);
}

// ---------------------------------------------------------------------------
// Sampler
// ---------------------------------------------------------------------------

struct Rng(u64);

impl Rng {
    const fn new(seed: u64) -> Self {
        Self(if seed == 0 { 0x9e37_79b9_7f4a_7c15 } else { seed })
    }
    fn next_f32(&mut self) -> f32 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        ((x.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 40) as f32) / ((1u32 << 24) as f32)
    }
}

fn sample(logits: &mut [f32], temperature: f32, topp: f32, rng: &mut Rng) -> usize {
    if temperature <= 0.0 {
        return logits
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map(|(i, _)| i)
            .unwrap_or(0);
    }

    for v in logits.iter_mut() {
        *v /= temperature;
    }
    softmax(logits);

    let r = rng.next_f32();
    let cutoff = (1.0 - topp) / (logits.len() - 1) as f32;
    let mut candidates: Vec<(usize, f32)> =
        logits.iter().copied().enumerate().filter(|&(_, p)| p >= cutoff).collect();
    candidates.sort_by(|a, b| b.1.total_cmp(&a.1));

    let mut cumulative = 0.0_f32;
    let mut last_idx = candidates.len().saturating_sub(1);
    for (i, &(_, p)) in candidates.iter().enumerate() {
        cumulative += p;
        if cumulative > topp {
            last_idx = i;
            break;
        }
    }

    let target = r * cumulative;
    let mut cdf = 0.0_f32;
    for &(tok, p) in &candidates[..=last_idx] {
        cdf += p;
        if target < cdf {
            return tok;
        }
    }
    candidates[last_idx].0
}

// ---------------------------------------------------------------------------
// Generation loop
// ---------------------------------------------------------------------------

fn generate(
    model: &Transformer,
    tok: &Tokenizer,
    prompt: &str,
    max_new_tokens: usize,
    temperature: f32,
    pool: &MatmulPool,
    mut on_piece: impl FnMut(&str) -> io::Result<()>,
) -> io::Result<(usize, f64)> {
    let mut state = RunState::new(&model.config);
    let prompt_tokens = if tok.is_chatml() {
        tok.format_chatml(prompt)
    } else {
        tok.encode(prompt, true)
    };
    if prompt_tokens.is_empty() {
        return Ok((0, 0.0));
    }

    let eos = tok.eos_token();
    let total_steps = (prompt_tokens.len() + max_new_tokens).min(model.config.seq_len);
    let mut rng = Rng::new(0x1337_cafe_babe_0001);

    let mut token = prompt_tokens[0];
    let mut generated = 0usize;
    let mut gen_start: Option<Instant> = None;

    for pos in 0..total_steps {
        forward(model, &mut state, token, pos, pool);

        let next = if pos + 1 < prompt_tokens.len() {
            prompt_tokens[pos + 1]
        } else {
            if gen_start.is_none() {
                gen_start = Some(Instant::now());
            }
            sample(&mut state.logits, temperature, 0.9, &mut rng)
        };

        if pos + 1 >= prompt_tokens.len() {
            if next == eos {
                break;
            }
            let piece = tok.decode(token, next);
            on_piece(&piece)?;
            generated += 1;
        } else if !tok.is_chatml() {
            let piece = tok.decode(token, next);
            on_piece(&piece)?;
        }
        token = next;
    }

    let elapsed = gen_start.map(|s| s.elapsed().as_secs_f64()).unwrap_or(0.0);
    Ok((generated, if elapsed > 0.0 { generated as f64 / elapsed } else { 0.0 }))
}

// ---------------------------------------------------------------------------
// Streaming web UI over `tiny_http`
// ---------------------------------------------------------------------------

const INDEX_HTML: &str = r#"<!doctype html>
<html>
<head><meta charset="utf-8"><title>PS3 Tiny LLM</title>
<style>
body { font-family: system-ui, sans-serif; max-width: 720px; margin: 2rem auto; padding: 0 1rem; background: #111; color: #eee; }
input, button { font-size: 1rem; padding: 0.5rem; }
input { width: 72%; background: #222; color: #eee; border: 1px solid #444; }
pre { white-space: pre-wrap; background: #1a1a1a; padding: 1rem; border-radius: 6px; min-height: 160px; line-height: 1.5; }
</style></head>
<body>
<h1>PlayStation 3 Tiny LLM</h1>
<form id="f">
  <input id="p" value="What is the PlayStation 3?" placeholder="Ask the PS3 anything..." />
  <button type="submit">Generate</button>
</form>
<pre id="out"></pre>
<script>
document.getElementById('f').onsubmit = async (e) => {
  e.preventDefault();
  const out = document.getElementById('out');
  out.textContent = 'Thinking on Cell PPU...';
  const q = encodeURIComponent(document.getElementById('p').value);
  const res = await fetch('/generate?prompt=' + q + '&steps=128&temp=0.6');
  const reader = res.body.getReader();
  const dec = new TextDecoder();
  let first = true;
  while (true) {
    const { done, value } = await reader.read();
    if (done) break;
    if (first) { out.textContent = ''; first = false; }
    out.textContent += dec.decode(value, { stream: true });
  }
};
</script>
</body></html>"#;

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
        } else if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
            out.push(bytes[i]);
            i += 1;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

struct ChannelReader {
    rx: mpsc::Receiver<Vec<u8>>,
    buf: Vec<u8>,
    offset: usize,
}

impl Read for ChannelReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.offset >= self.buf.len() {
            match self.rx.recv() {
                Ok(chunk) => {
                    self.buf = chunk;
                    self.offset = 0;
                }
                Err(_) => return Ok(0),
            }
        }
        let n = (self.buf.len() - self.offset).min(out.len());
        out[..n].copy_from_slice(&self.buf[self.offset..self.offset + n]);
        self.offset += n;
        Ok(n)
    }
}

fn handle_request(
    request: tiny_http::Request,
    model: Arc<Transformer>,
    tok: Arc<Tokenizer>,
    pool: Arc<std::sync::Mutex<MatmulPool>>,
) -> io::Result<()> {
    let url = request.url().to_owned();

    if let Some(query) = url.strip_prefix("/generate?") {
        let mut prompt = String::from("What is the PlayStation 3?");
        let mut steps = 128usize;
        let mut temp = 0.6_f32;
        for pair in query.split('&') {
            if let Some((k, v)) = pair.split_once('=') {
                match k {
                    "prompt" => prompt = percent_decode(v),
                    "steps" => steps = v.parse().unwrap_or(steps),
                    "temp" => temp = v.parse().unwrap_or(temp),
                    _ => {}
                }
            }
        }

        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        thread::spawn(move || {
            let pool = pool.lock().unwrap();
            let res = generate(&model, &tok, &prompt, steps, temp, &pool, |piece| {
                if !piece.is_empty() && tx.send(piece.as_bytes().to_vec()).is_err() {
                    return Err(io::Error::new(io::ErrorKind::BrokenPipe, "client closed"));
                }
                Ok(())
            });
            if let Ok((count, tps)) = res {
                let backend = pool.backend_label();
                let footer = format!("\n\n[{count} tokens @ {tps:.2} tok/s on {backend}]");
                let _ = tx.send(footer.into_bytes());
            }
        });

        let headers = vec![
            Header::from_bytes("Content-Type", "text/plain; charset=utf-8").unwrap(),
            Header::from_bytes("X-Content-Type-Options", "nosniff").unwrap(),
            Header::from_bytes("Cache-Control", "no-cache").unwrap(),
        ];
        let reader = ChannelReader { rx, buf: Vec::new(), offset: 0 };
        let response = Response::new(StatusCode(200), headers, reader, None, None)
            .with_chunked_threshold(1);
        request.respond(response)
    } else {
        let header = Header::from_bytes("Content-Type", "text/html; charset=utf-8").unwrap();
        let response = Response::from_string(INDEX_HTML).with_header(header);
        request.respond(response)
    }
}

// ---------------------------------------------------------------------------
// Entrypoint
// ---------------------------------------------------------------------------

fn find_first_existing<'a>(candidates: &'a [&'a str]) -> Option<&'a Path> {
    candidates.iter().map(Path::new).find(|p| p.exists())
}

fn main() {
    let n_threads = thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    println!("=== PlayStation 3 Tiny LLM (Rust std, {n_threads} threads) ===");

    let gguf_candidates = [
        "/app_home/SmolLM2-135M-Instruct-Q8_0.gguf",
        "/dev_hdd0/tmp/SmolLM2-135M-Instruct-Q8_0.gguf",
        "SmolLM2-135M-Instruct-Q8_0.gguf",
        "/app_home/model.gguf",
        "/dev_hdd0/tmp/model.gguf",
        "model.gguf",
    ];
    let bin_candidates = [
        "/app_home/stories42M.bin",
        "/dev_hdd0/tmp/stories42M.bin",
        "/app_home/stories15M.bin",
        "/dev_hdd0/tmp/stories15M.bin",
        "stories42M.bin",
        "stories15M.bin",
    ];
    let tok_candidates = [
        "/app_home/tokenizer.bin",
        "/dev_hdd0/tmp/tokenizer.bin",
        "tokenizer.bin",
    ];

    let matmul_pool = MatmulPool::new(n_threads);
    println!("Matmul backend: {}", matmul_pool.backend_label());
    let pool = Arc::new(std::sync::Mutex::new(matmul_pool));

    let t0 = Instant::now();
    let (model, tok) = if let Some(gguf_path) = find_first_existing(&gguf_candidates) {
        println!("Loading GGUF model from {}...", gguf_path.display());
        Transformer::load_gguf(gguf_path).expect("failed to load GGUF model")
    } else if let (Some(bin_path), Some(tok_path)) =
        (find_first_existing(&bin_candidates), find_first_existing(&tok_candidates))
    {
        println!("Loading llama2.c model from {}...", bin_path.display());
        Transformer::load_llama2_bin(bin_path, tok_path).expect("failed to load llama2.c model")
    } else {
        eprintln!("Could not find model. Checked GGUF: {gguf_candidates:?}");
        return;
    };

    let model = Arc::new(model);
    let tok = Arc::new(tok);
    println!("Loaded {:?} in {:.2?}", model.config, t0.elapsed());

    // // 1. Immediate TTY demo
    // let demo_prompt =
    //     if tok.is_chatml() { "What is the PlayStation 3?" } else { "Once upon a time" };
    // println!("\n--- Prompt: {demo_prompt} ---");
    // let (count, tps) = {
    //     let pool_guard = pool.lock().unwrap();
    //     generate(&model, &tok, demo_prompt, 96, 0.6, &pool_guard, |piece| {
    //         print!("{piece}");
    //         io::stdout().flush()
    //     })
    //     .expect("generation failed")
    // };
    // println!("\n--- Done: {count} tokens ({tps:.2} tok/s) ---\n");

    // 2. Serve live streaming web UI on port 8080 via `tiny_http`
    match Server::http("0.0.0.0:8080") {
        Ok(server) => {
            println!("HTTP streaming UI listening on http://0.0.0.0:8080/");
            let poll_timeout = std::time::Duration::from_millis(500);
            loop {
                match server.recv_timeout(poll_timeout) {
                    Ok(Some(request)) => {
                        let model = Arc::clone(&model);
                        let tok = Arc::clone(&tok);
                        let pool = Arc::clone(&pool);
                        thread::spawn(move || {
                            if let Err(e) = handle_request(request, model, tok, pool) {
                                eprintln!("client error: {e}");
                            }
                        });
                    }
                    Ok(None) => thread::yield_now(),
                    Err(e) => {
                        eprintln!("HTTP accept error: {e}");
                        break;
                    }
                }
            }
        }
        Err(e) => eprintln!("HTTP bind failed: {e}"),
    }
}
