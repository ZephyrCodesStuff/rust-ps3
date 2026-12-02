//! Unified BPE tokenizer supporting:
//! - GPT-2 byte-level BPE (from GGUF `tokenizer.ggml.tokens` + `merges`, e.g. SmolLM2)
//! - SentencePiece BPE (from `llama2.c` `tokenizer.bin`, e.g. TinyStories)

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufReader, Read};
use std::path::Path;

pub enum Tokenizer {
    Gpt2Bpe(Box<Gpt2Tokenizer>),
    Llama2Bin(Llama2Tokenizer),
}

impl Tokenizer {
    pub fn encode(&self, text: &str, bos: bool) -> Vec<usize> {
        match self {
            Tokenizer::Gpt2Bpe(t) => t.encode(text),
            Tokenizer::Llama2Bin(t) => t.encode(text, bos),
        }
    }

    pub fn decode(&self, prev_token: usize, token: usize) -> String {
        match self {
            Tokenizer::Gpt2Bpe(t) => t.decode(token),
            Tokenizer::Llama2Bin(t) => t.decode(prev_token, token),
        }
    }

    pub fn eos_token(&self) -> usize {
        match self {
            Tokenizer::Gpt2Bpe(t) => t.eos_id,
            Tokenizer::Llama2Bin(_) => 1,
        }
    }

    pub fn is_chatml(&self) -> bool {
        matches!(self, Tokenizer::Gpt2Bpe(_))
    }

    pub fn format_chatml(&self, user_prompt: &str) -> Vec<usize> {
        match self {
            Tokenizer::Gpt2Bpe(t) => t.encode_chatml(user_prompt),
            Tokenizer::Llama2Bin(t) => t.encode(user_prompt, true),
        }
    }
}

// ---------------------------------------------------------------------------
// GPT-2 byte-level BPE (SmolLM2 GGUF)
// ---------------------------------------------------------------------------

fn gpt2_byte_tables() -> ([char; 256], HashMap<char, u8>) {
    let mut to_char = ['\0'; 256];
    let mut to_byte = HashMap::with_capacity(256);
    let mut is_direct = [false; 256];

    for b in (b'!'..=b'~').chain(0xA1..=0xAC).chain(0xAE..=0xFF) {
        is_direct[b as usize] = true;
        let ch = char::from(b);
        to_char[b as usize] = ch;
        to_byte.insert(ch, b);
    }

    let mut extra = 0u32;
    for b in 0u8..=255 {
        if !is_direct[b as usize] {
            let ch = char::from_u32(256 + extra).unwrap();
            to_char[b as usize] = ch;
            to_byte.insert(ch, b);
            extra += 1;
        }
    }

    (to_char, to_byte)
}

pub struct Gpt2Tokenizer {
    vocab: Vec<String>,
    token_to_id: HashMap<String, usize>,
    merges: HashMap<(String, String), usize>,
    byte_to_char: [char; 256],
    char_to_byte: HashMap<char, u8>,
    pub eos_id: usize,
    im_start_id: Option<usize>,
    im_end_id: Option<usize>,
}

impl Gpt2Tokenizer {
    pub fn from_gguf(tokens: Vec<String>, merge_lines: Vec<String>, eos_id: usize) -> Self {
        let mut token_to_id = HashMap::with_capacity(tokens.len());
        for (i, tok) in tokens.iter().enumerate() {
            token_to_id.entry(tok.clone()).or_insert(i);
        }
        let mut merges = HashMap::with_capacity(merge_lines.len());
        for (rank, line) in merge_lines.into_iter().enumerate() {
            if let Some((a, b)) = line.split_once(' ') {
                merges.insert((a.to_owned(), b.to_owned()), rank);
            }
        }
        let (byte_to_char, char_to_byte) = gpt2_byte_tables();
        let im_start_id = token_to_id.get("<|im_start|>").copied();
        let im_end_id = token_to_id.get("<|im_end|>").copied();
        let eos_id = im_end_id.unwrap_or(eos_id);
        Self {
            vocab: tokens,
            token_to_id,
            merges,
            byte_to_char,
            char_to_byte,
            eos_id,
            im_start_id,
            im_end_id,
        }
    }

    pub fn encode_chatml(&self, user_prompt: &str) -> Vec<usize> {
        let mut ids = Vec::new();
        if let (Some(im_start), Some(im_end)) = (self.im_start_id, self.im_end_id) {
            ids.push(im_start);
            ids.extend(self.encode("system\nYou are a helpful, concise AI assistant running on a PlayStation 3."));
            ids.push(im_end);
            ids.extend(self.encode("\n"));
            ids.push(im_start);
            ids.extend(self.encode("user\n"));
            ids.extend(self.encode(user_prompt));
            ids.push(im_end);
            ids.extend(self.encode("\n"));
            ids.push(im_start);
            ids.extend(self.encode("assistant\n"));
        } else {
            ids.extend(self.encode(user_prompt));
        }
        ids
    }

    pub fn encode(&self, text: &str) -> Vec<usize> {
        let mut out = Vec::new();
        for chunk in pre_tokenize(text) {
            let mut pieces: Vec<String> =
                chunk.bytes().map(|b| self.byte_to_char[b as usize].to_string()).collect();
            while pieces.len() >= 2 {
                let mut best_rank = usize::MAX;
                let mut best_idx = None;
                for i in 0..pieces.len() - 1 {
                    // Look up merge rank
                    if let Some(&rank) = self.merges.get(&(pieces[i].clone(), pieces[i + 1].clone()))
                    {
                        if rank < best_rank {
                            best_rank = rank;
                            best_idx = Some(i);
                        }
                    }
                }
                match best_idx {
                    Some(i) => {
                        let next = pieces.remove(i + 1);
                        pieces[i].push_str(&next);
                    }
                    None => break,
                }
            }
            for p in pieces {
                if let Some(&id) = self.token_to_id.get(&p) {
                    out.push(id);
                }
            }
        }
        out
    }

    pub fn decode(&self, token: usize) -> String {
        if token >= self.vocab.len() {
            return String::new();
        }
        let s = &self.vocab[token];
        if s.starts_with("<|") && s.ends_with("|>") {
            return String::new();
        }
        let mut bytes = Vec::with_capacity(s.len());
        for ch in s.chars() {
            if let Some(&b) = self.char_to_byte.get(&ch) {
                bytes.push(b);
            } else {
                let mut buf = [0u8; 4];
                bytes.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
            }
        }
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

/// Lightweight GPT-2-style pre-tokenizer: keeps a single leading space attached
/// to the following word/number, and isolates newlines & punctuation runs.
fn pre_tokenize(text: &str) -> Vec<&str> {
    let mut chunks = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let start = i;
        if bytes[i] == b'\n' || bytes[i] == b'\r' {
            i += 1;
            chunks.push(&text[start..i]);
            continue;
        }
        // Optional single leading space before a word or number
        if bytes[i] == b' ' && i + 1 < bytes.len() && bytes[i + 1] != b' ' && bytes[i + 1] != b'\n'
        {
            i += 1;
        }
        if bytes[i].is_ascii_alphabetic() || bytes[i] >= 0x80 {
            while i < bytes.len() && (bytes[i].is_ascii_alphabetic() || bytes[i] >= 0x80) {
                i += 1;
            }
        } else if bytes[i].is_ascii_digit() {
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
        } else if bytes[i] == b' ' {
            while i < bytes.len() && bytes[i] == b' ' {
                i += 1;
            }
        } else {
            i += 1;
        }
        chunks.push(&text[start..i]);
    }
    chunks
}

// ---------------------------------------------------------------------------
// SentencePiece BPE (`llama2.c` `tokenizer.bin`)
// ---------------------------------------------------------------------------

pub struct Llama2Tokenizer {
    vocab: Vec<String>,
    scores: Vec<f32>,
    lookup: HashMap<String, usize>,
}

impl Llama2Tokenizer {
    pub fn load(path: &Path, vocab_size: usize) -> io::Result<Self> {
        let mut r = BufReader::new(File::open(path)?);
        let mut b4 = [0u8; 4];
        r.read_exact(&mut b4)?; // max_token_len
        let mut vocab = Vec::with_capacity(vocab_size);
        let mut scores = Vec::with_capacity(vocab_size);
        let mut lookup = HashMap::with_capacity(vocab_size);

        for id in 0..vocab_size {
            r.read_exact(&mut b4)?;
            let score = f32::from_le_bytes(b4);
            r.read_exact(&mut b4)?;
            let len = i32::from_le_bytes(b4) as usize;
            let mut bytes = vec![0u8; len];
            r.read_exact(&mut bytes)?;
            let piece = String::from_utf8_lossy(&bytes).into_owned();
            lookup.entry(piece.clone()).or_insert(id);
            vocab.push(piece);
            scores.push(score);
        }

        Ok(Self { vocab, scores, lookup })
    }

    pub fn decode(&self, prev_token: usize, token: usize) -> String {
        let piece = &self.vocab[token];
        let piece = if prev_token == 1 && piece.starts_with(' ') { &piece[1..] } else { piece };
        if piece.len() == 6 && piece.starts_with("<0x") && piece.ends_with('>') {
            if let Ok(byte) = u8::from_str_radix(&piece[3..5], 16) {
                return (byte as char).to_string();
            }
        }
        piece.to_owned()
    }

    pub fn encode(&self, text: &str, bos: bool) -> Vec<usize> {
        let mut tokens = Vec::new();
        if bos {
            tokens.push(1);
        }
        if !text.is_empty() {
            if let Some(&space_id) = self.lookup.get(" ") {
                tokens.push(space_id);
            }
        }
        for ch in text.chars() {
            let mut buf = [0u8; 4];
            let s = ch.encode_utf8(&mut buf);
            if let Some(&id) = self.lookup.get(s) {
                tokens.push(id);
            } else {
                for &b in s.as_bytes() {
                    tokens.push((b as usize) + 3);
                }
            }
        }

        let mut merged = String::new();
        loop {
            let mut best_score = f32::NEG_INFINITY;
            let mut best_id = 0usize;
            let mut best_idx = None;
            for i in 0..tokens.len().saturating_sub(1) {
                merged.clear();
                merged.push_str(&self.vocab[tokens[i]]);
                merged.push_str(&self.vocab[tokens[i + 1]]);
                if let Some(&id) = self.lookup.get(&merged) {
                    if self.scores[id] > best_score {
                        best_score = self.scores[id];
                        best_id = id;
                        best_idx = Some(i);
                    }
                }
            }
            match best_idx {
                Some(idx) => {
                    tokens[idx] = best_id;
                    tokens.remove(idx + 1);
                }
                None => break,
            }
        }
        tokens
    }
}
