use ps3_rsx_asm::{FpAsm, FpOp, FpReg, FpSrc, Swizzle, VpAsm, VpDst, VpSrc, VpVecOp, WriteMask};
use quote::quote;
use syn::parse::{Parse, ParseStream};
use syn::spanned::Spanned;
use syn::{Expr, Ident, Lit, Result, Token, UnOp};

struct ShaderProgramInput {
    insns: Vec<ShaderInsn>,
}

struct ShaderInsn {
    mnemonic: Ident,
    operands: Vec<Expr>,
}

impl Parse for ShaderProgramInput {
    fn parse(input: ParseStream<'_>) -> Result<Self> {
        let mut insns = Vec::new();
        while !input.is_empty() {
            if input.peek(Token![;]) {
                input.parse::<Token![;]>()?;
                continue;
            }
            let mnemonic: Ident = input.parse()?;
            let mut operands = Vec::new();
            while !input.is_empty() && !input.peek(Token![;]) {
                operands.push(input.parse::<Expr>()?);
                if input.peek(Token![,]) {
                    input.parse::<Token![,]>()?;
                } else {
                    break;
                }
            }
            if !input.is_empty() {
                input.parse::<Token![;]>()?;
            }
            insns.push(ShaderInsn { mnemonic, operands });
        }
        Ok(Self { insns })
    }
}

fn bare_ident(expr: &Expr) -> Option<&Ident> {
    if let Expr::Path(ep) = expr {
        if ep.qself.is_none() && ep.path.leading_colon.is_none() && ep.path.segments.len() == 1 {
            let seg = &ep.path.segments[0];
            if seg.arguments.is_empty() {
                return Some(&seg.ident);
            }
        }
    }
    None
}

fn parse_write_mask(ident: &Ident) -> Result<WriteMask> {
    let s = ident.to_string();
    let mut bits = 0u8;
    for ch in s.chars() {
        match ch {
            'x' | 'r' => bits |= 0b1000,
            'y' | 'g' => bits |= 0b0100,
            'z' | 'b' => bits |= 0b0010,
            'w' | 'a' => bits |= 0b0001,
            _ => {
                return Err(syn::Error::new(
                    ident.span(),
                    format!("invalid write mask `.{s}` (expected combination of x/y/z/w)"),
                ));
            }
        }
    }
    if bits == 0 {
        return Err(syn::Error::new(ident.span(), "empty write mask"));
    }
    Ok(WriteMask::from_bits(bits))
}

fn parse_swizzle(ident: &Ident) -> Result<Swizzle> {
    let s = ident.to_string();
    let mut comps = [0u8; 4];
    let chars: Vec<char> = s.chars().collect();
    if chars.is_empty() || chars.len() > 4 {
        return Err(syn::Error::new(
            ident.span(),
            format!("swizzle `.{s}` must have 1 to 4 components"),
        ));
    }
    for (i, ch) in chars.iter().enumerate() {
        comps[i] = match ch {
            'x' | 'r' => 0,
            'y' | 'g' => 1,
            'z' | 'b' => 2,
            'w' | 'a' => 3,
            _ => {
                return Err(syn::Error::new(
                    ident.span(),
                    format!("invalid swizzle component `{ch}` in `.{s}`"),
                ));
            }
        };
    }
    let last = comps[chars.len() - 1];
    for slot in &mut comps[chars.len()..] {
        *slot = last;
    }
    Ok(Swizzle::new(comps[0], comps[1], comps[2], comps[3]))
}

fn split_field(expr: &Expr) -> Result<(&Expr, Option<&Ident>)> {
    if let Expr::Field(ef) = expr {
        if let syn::Member::Named(ref member) = ef.member {
            return Ok((&ef.base, Some(member)));
        }
        return Err(syn::Error::new(ef.span(), "unexpected tuple field"));
    }
    Ok((expr, None))
}

fn eval_f32(expr: &Expr) -> Result<f32> {
    match expr {
        Expr::Lit(el) => match &el.lit {
            Lit::Float(lf) => lf.base10_parse::<f32>(),
            Lit::Int(li) => li.base10_parse::<i64>().map(|v| v as f32),
            _ => Err(syn::Error::new(expr.span(), "expected numeric literal")),
        },
        Expr::Unary(eu) if matches!(eu.op, UnOp::Neg(_)) => eval_f32(&eu.expr).map(|v| -v),
        Expr::Paren(ep) => eval_f32(&ep.expr),
        _ => Err(syn::Error::new(
            expr.span(),
            "expected compile-time float literal",
        )),
    }
}

// ---------------------------------------------------------------------------
// Vertex Program (`rsx_vp!`)
// ---------------------------------------------------------------------------

fn parse_vp_dst(expr: &Expr) -> Result<(VpDst, WriteMask)> {
    let (base, field) = split_field(expr)?;
    let mask = match field {
        Some(m) => parse_write_mask(m)?,
        None => WriteMask::XYZW,
    };
    let Some(ident) = bare_ident(base) else {
        return Err(syn::Error::new(base.span(), "expected VP destination register"));
    };
    let name = ident.to_string();
    let dst = match name.as_str() {
        "o_pos" | "o_hpos" | "hpos" => VpDst::HPOS,
        "o_col0" => VpDst::COL0,
        "o_col1" => VpDst::COL1,
        "o_fog" => VpDst::FOGC,
        "o_psiz" => VpDst::PSIZ,
        _ if name.starts_with("o_tex") => {
            let idx: u8 = name[5..].parse().map_err(|_| {
                syn::Error::new(ident.span(), format!("invalid VP output `{name}`"))
            })?;
            if idx >= 8 {
                return Err(syn::Error::new(ident.span(), "o_tex index must be 0..8"));
            }
            VpDst::o(7 + idx)
        }
        _ if name.starts_with('o') => {
            let idx: u8 = name[1..].parse().map_err(|_| {
                syn::Error::new(ident.span(), format!("invalid VP output `{name}`"))
            })?;
            if idx >= 16 {
                return Err(syn::Error::new(ident.span(), "o[N] index must be 0..16"));
            }
            VpDst::o(idx)
        }
        _ if name.starts_with('r') => {
            let idx: u8 = name[1..].parse().map_err(|_| {
                syn::Error::new(ident.span(), format!("invalid VP temp `{name}`"))
            })?;
            if idx >= 32 {
                return Err(syn::Error::new(ident.span(), "r[N] index must be 0..32"));
            }
            VpDst::r(idx)
        }
        _ => {
            return Err(syn::Error::new(
                ident.span(),
                format!("unknown VP destination `{name}`"),
            ));
        }
    };
    Ok((dst, mask))
}

fn parse_vp_src(expr: &Expr) -> Result<VpSrc> {
    if let Expr::Unary(eu) = expr {
        if matches!(eu.op, UnOp::Neg(_)) {
            return Ok(parse_vp_src(&eu.expr)?.neg());
        }
    }
    let (base, field) = split_field(expr)?;
    let swz = match field {
        Some(m) => parse_swizzle(m)?,
        None => Swizzle::XYZW,
    };
    let Some(ident) = bare_ident(base) else {
        return Err(syn::Error::new(base.span(), "expected VP source register"));
    };
    let name = ident.to_string();
    let src = if let Some(rest) = name.strip_prefix('v') {
        let idx: u8 = rest.parse().map_err(|_| {
            syn::Error::new(ident.span(), format!("invalid VP input `{name}`"))
        })?;
        if idx >= 16 {
            return Err(syn::Error::new(ident.span(), "v[N] index must be 0..16"));
        }
        VpSrc::v(idx)
    } else if let Some(rest) = name.strip_prefix('r') {
        let idx: u8 = rest.parse().map_err(|_| {
            syn::Error::new(ident.span(), format!("invalid VP temp `{name}`"))
        })?;
        if idx >= 32 {
            return Err(syn::Error::new(ident.span(), "r[N] index must be 0..32"));
        }
        VpSrc::r(idx)
    } else if let Some(rest) = name.strip_prefix('c') {
        let idx: u16 = rest.parse().map_err(|_| {
            syn::Error::new(ident.span(), format!("invalid VP const `{name}`"))
        })?;
        if idx >= 468 {
            return Err(syn::Error::new(ident.span(), "c[N] index must be 0..468"));
        }
        VpSrc::c(idx)
    } else {
        return Err(syn::Error::new(
            ident.span(),
            format!("unknown VP source `{name}` (expected vN, rN, or cN)"),
        ));
    };
    Ok(src.swz(swz))
}

pub fn expand_vp(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    let parsed = match syn::parse::<ShaderProgramInput>(input) {
        Ok(v) => v,
        Err(e) => return e.to_compile_error().into(),
    };

    let mut vp = VpAsm::new();
    for insn in &parsed.insns {
        let name = insn.mnemonic.to_string();
        let ops = &insn.operands;
        let check_len = |expected: usize| -> Result<()> {
            if ops.len() != expected {
                Err(syn::Error::new(
                    insn.mnemonic.span(),
                    format!("RSX VP `{name}` expects {expected} operand(s), got {}", ops.len()),
                ))
            } else {
                Ok(())
            }
        };

        let res: Result<()> = (|| match name.as_str() {
            "mov" => {
                check_len(2)?;
                let (dst, mask) = parse_vp_dst(&ops[0])?;
                let s0 = parse_vp_src(&ops[1])?;
                vp.mov(dst, mask, s0);
                Ok(())
            }
            "mul" | "dp3" | "dp4" | "min" | "max" => {
                check_len(3)?;
                let (dst, mask) = parse_vp_dst(&ops[0])?;
                let s0 = parse_vp_src(&ops[1])?;
                let s1 = parse_vp_src(&ops[2])?;
                let op = match name.as_str() {
                    "mul" => VpVecOp::Mul,
                    "dp3" => VpVecOp::Dp3,
                    "dp4" => VpVecOp::Dp4,
                    "min" => VpVecOp::Min,
                    "max" => VpVecOp::Max,
                    _ => unreachable!(),
                };
                vp.emit_vec(op, dst, mask, s0, s1, VpSrc::NONE);
                Ok(())
            }
            "add" => {
                check_len(3)?;
                let (dst, mask) = parse_vp_dst(&ops[0])?;
                let s0 = parse_vp_src(&ops[1])?;
                let s2 = parse_vp_src(&ops[2])?;
                vp.add(dst, mask, s0, s2);
                Ok(())
            }
            "mad" => {
                check_len(4)?;
                let (dst, mask) = parse_vp_dst(&ops[0])?;
                let s0 = parse_vp_src(&ops[1])?;
                let s1 = parse_vp_src(&ops[2])?;
                let s2 = parse_vp_src(&ops[3])?;
                vp.mad(dst, mask, s0, s1, s2);
                Ok(())
            }
            _ => Err(syn::Error::new(
                insn.mnemonic.span(),
                format!("unknown RSX VP instruction `{name}`"),
            )),
        })();

        if let Err(e) = res {
            return e.to_compile_error().into();
        }
    }

    let instruction_count = vp.instruction_count();
    let attribute_input_mask = vp.attribute_input_mask();
    let attribute_output_mask = vp.attribute_output_mask();
    let registers = vp.registers();
    let words = vp.finish();

    quote! {
        CompiledVp {
            words: [#(#words),*],
            instruction_count: #instruction_count,
            attribute_input_mask: #attribute_input_mask,
            attribute_output_mask: #attribute_output_mask,
            registers: #registers,
        }
    }
    .into()
}

// ---------------------------------------------------------------------------
// Fragment Program (`rsx_fp!`)
// ---------------------------------------------------------------------------

fn parse_fp_dst(expr: &Expr) -> Result<(FpReg, WriteMask)> {
    let (base, field) = split_field(expr)?;
    let mask = match field {
        Some(m) => parse_write_mask(m)?,
        None => WriteMask::XYZW,
    };
    let Some(ident) = bare_ident(base) else {
        return Err(syn::Error::new(base.span(), "expected FP destination register"));
    };
    let name = ident.to_string();
    let reg = if let Some(rest) = name.strip_prefix('r') {
        let idx: u8 = rest.parse().map_err(|_| {
            syn::Error::new(ident.span(), format!("invalid FP register `{name}`"))
        })?;
        if idx >= 48 {
            return Err(syn::Error::new(ident.span(), "r[N] index must be 0..48"));
        }
        FpReg::r(idx)
    } else if let Some(rest) = name.strip_prefix('h') {
        let idx: u8 = rest.parse().map_err(|_| {
            syn::Error::new(ident.span(), format!("invalid FP half register `{name}`"))
        })?;
        if idx >= 48 {
            return Err(syn::Error::new(ident.span(), "h[N] index must be 0..48"));
        }
        FpReg::h(idx)
    } else {
        return Err(syn::Error::new(
            ident.span(),
            format!("unknown FP destination `{name}` (expected rN or hN)"),
        ));
    };
    Ok((reg, mask))
}

fn parse_fp_src(expr: &Expr) -> Result<FpSrc> {
    if let Expr::Unary(eu) = expr {
        if matches!(eu.op, UnOp::Neg(_)) {
            return Ok(parse_fp_src(&eu.expr)?.neg());
        }
    }
    if let Expr::Array(arr) = expr {
        if arr.elems.len() != 4 {
            return Err(syn::Error::new(
                arr.span(),
                "inline FP constant must have 4 float elements `[x, y, z, w]`",
            ));
        }
        let mut vals = [0.0f32; 4];
        for (i, elem) in arr.elems.iter().enumerate() {
            vals[i] = eval_f32(elem)?;
        }
        return Ok(FpSrc::const4(vals));
    }

    let (base, field) = split_field(expr)?;
    let swz = match field {
        Some(m) => parse_swizzle(m)?,
        None => Swizzle::XYZW,
    };
    let Some(ident) = bare_ident(base) else {
        return Err(syn::Error::new(base.span(), "expected FP source register"));
    };
    let name = ident.to_string();
    let src = match name.as_str() {
        "v_wpos" => FpSrc::input(0),
        "v_col0" => FpSrc::COL0,
        "v_col1" => FpSrc::COL1,
        "v_fog" => FpSrc::FOGC,
        _ if name.starts_with("v_tex") => {
            let idx: u8 = name[5..].parse().map_err(|_| {
                syn::Error::new(ident.span(), format!("invalid FP texcoord `{name}`"))
            })?;
            if idx >= 10 {
                return Err(syn::Error::new(ident.span(), "v_tex index must be 0..10"));
            }
            FpSrc::texcoord(idx)
        }
        _ if name.starts_with('r') => {
            let idx: u8 = name[1..].parse().map_err(|_| {
                syn::Error::new(ident.span(), format!("invalid FP register `{name}`"))
            })?;
            if idx >= 48 {
                return Err(syn::Error::new(ident.span(), "r[N] index must be 0..48"));
            }
            FpSrc::r(idx)
        }
        _ if name.starts_with('h') => {
            let idx: u8 = name[1..].parse().map_err(|_| {
                syn::Error::new(ident.span(), format!("invalid FP half register `{name}`"))
            })?;
            if idx >= 48 {
                return Err(syn::Error::new(ident.span(), "h[N] index must be 0..48"));
            }
            FpSrc::h(idx)
        }
        _ => {
            return Err(syn::Error::new(
                ident.span(),
                format!("unknown FP source `{name}`"),
            ));
        }
    };
    Ok(src.swz(swz))
}

fn parse_tex_unit(expr: &Expr) -> Result<u8> {
    if let Some(ident) = bare_ident(expr) {
        let s = ident.to_string();
        if let Some(rest) = s.strip_prefix("tex") {
            let idx: u8 = rest.parse().map_err(|_| {
                syn::Error::new(ident.span(), format!("invalid texture unit `{s}`"))
            })?;
            if idx < 16 {
                return Ok(idx);
            }
        }
    }
    if let Expr::Lit(el) = expr {
        if let Lit::Int(li) = &el.lit {
            let idx = li.base10_parse::<u8>()?;
            if idx < 16 {
                return Ok(idx);
            }
        }
    }
    Err(syn::Error::new(
        expr.span(),
        "expected texture unit `tex0`..`tex15` or `0`..`15`",
    ))
}

pub fn expand_fp(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    let parsed = match syn::parse::<ShaderProgramInput>(input) {
        Ok(v) => v,
        Err(e) => return e.to_compile_error().into(),
    };

    let mut fp = FpAsm::new();
    for insn in &parsed.insns {
        let raw_name = insn.mnemonic.to_string();
        let (base_name, sat) = raw_name
            .strip_suffix("_sat")
            .map_or((raw_name.as_str(), false), |b| (b, true));
        let ops = &insn.operands;
        let check_len = |expected: usize| -> Result<()> {
            if ops.len() != expected {
                Err(syn::Error::new(
                    insn.mnemonic.span(),
                    format!(
                        "RSX FP `{raw_name}` expects {expected} operand(s), got {}",
                        ops.len()
                    ),
                ))
            } else {
                Ok(())
            }
        };

        let res: Result<()> = (|| match base_name {
            "mov" | "rcp" | "rsq" | "ex2" | "lg2" | "cos" | "sin" | "frc" | "flr" | "nrm" => {
                check_len(2)?;
                let (dst, mask) = parse_fp_dst(&ops[0])?;
                let s0 = parse_fp_src(&ops[1])?;
                let op = match base_name {
                    "mov" => FpOp::Mov,
                    "rcp" => FpOp::Rcp,
                    "rsq" => FpOp::Rsq,
                    "ex2" => FpOp::Ex2,
                    "lg2" => FpOp::Lg2,
                    "cos" => FpOp::Cos,
                    "sin" => FpOp::Sin,
                    "frc" => FpOp::Frc,
                    "flr" => FpOp::Flr,
                    "nrm" => FpOp::Nrm,
                    _ => unreachable!(),
                };
                fp.emit(op, dst, mask, sat, 0, s0, FpSrc::ZERO_REG, FpSrc::ZERO_REG);
                Ok(())
            }
            "mul" | "add" | "dp3" | "dp4" | "min" | "max" | "pow" => {
                check_len(3)?;
                let (dst, mask) = parse_fp_dst(&ops[0])?;
                let s0 = parse_fp_src(&ops[1])?;
                let s1 = parse_fp_src(&ops[2])?;
                let op = match base_name {
                    "mul" => FpOp::Mul,
                    "add" => FpOp::Add,
                    "dp3" => FpOp::Dp3,
                    "dp4" => FpOp::Dp4,
                    "min" => FpOp::Min,
                    "max" => FpOp::Max,
                    "pow" => FpOp::Pow,
                    _ => unreachable!(),
                };
                fp.emit(op, dst, mask, sat, 0, s0, s1, FpSrc::ZERO_REG);
                Ok(())
            }
            "mad" | "lrp" => {
                check_len(4)?;
                let (dst, mask) = parse_fp_dst(&ops[0])?;
                let s0 = parse_fp_src(&ops[1])?;
                let s1 = parse_fp_src(&ops[2])?;
                let s2 = parse_fp_src(&ops[3])?;
                let op = if base_name == "mad" {
                    FpOp::Mad
                } else {
                    FpOp::Lrp
                };
                fp.emit(op, dst, mask, sat, 0, s0, s1, s2);
                Ok(())
            }
            "tex" | "txp" => {
                check_len(3)?;
                let (dst, mask) = parse_fp_dst(&ops[0])?;
                let coord = parse_fp_src(&ops[1])?;
                let unit = parse_tex_unit(&ops[2])?;
                let op = if base_name == "tex" {
                    FpOp::Tex
                } else {
                    FpOp::Txp
                };
                fp.emit(op, dst, mask, sat, unit, coord, FpSrc::ZERO_REG, FpSrc::ZERO_REG);
                Ok(())
            }
            _ => Err(syn::Error::new(
                insn.mnemonic.span(),
                format!("unknown RSX FP instruction `{raw_name}`"),
            )),
        })();

        if let Err(e) = res {
            return e.to_compile_error().into();
        }
    }

    let attribute_input_mask = fp.attribute_input_mask();
    let texcoords = fp.texcoords();
    let texcoords_2d = fp.texcoords_2d();
    let control = fp.control();
    let registers = fp.registers();
    let words = fp.finish();

    quote! {
        CompiledFp {
            words: [#(#words),*],
            attribute_input_mask: #attribute_input_mask,
            texcoords: #texcoords,
            texcoords_2d: #texcoords_2d,
            texcoords_centroid: 0,
            control: #control,
            registers: #registers,
        }
    }
    .into()
}
