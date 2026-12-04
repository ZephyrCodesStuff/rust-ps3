use std::collections::HashMap;

use proc_macro2::{Span, TokenStream};
use ps3_spu_asm::{Channel, Label, Reg, SpuAsm, Target};
use quote::{format_ident, quote};
use syn::parse::{Parse, ParseStream};
use syn::spanned::Spanned;
use syn::{parenthesized, Expr, Ident, Lit, Result, Token, UnOp};

struct SpuAsmInput {
    asm_expr: Expr,
    items: Vec<AsmItem>,
}

struct SpuProgramInput {
    items: Vec<AsmItem>,
}

enum AsmItem {
    Label(Ident),
    Insn(InsnStmt),
}

struct InsnStmt {
    mnemonic: Ident,
    operands: Vec<Expr>,
}

impl Parse for SpuAsmInput {
    fn parse(input: ParseStream<'_>) -> Result<Self> {
        let asm_expr: Expr = input.parse()?;
        input.parse::<Token![;]>()?;
        let items = parse_items(input)?;
        Ok(Self { asm_expr, items })
    }
}

impl Parse for SpuProgramInput {
    fn parse(input: ParseStream<'_>) -> Result<Self> {
        Ok(Self {
            items: parse_items(input)?,
        })
    }
}

fn parse_items(input: ParseStream<'_>) -> Result<Vec<AsmItem>> {
    let mut items = Vec::new();
    while !input.is_empty() {
        // Skip stray semicolons
        if input.peek(Token![;]) {
            input.parse::<Token![;]>()?;
            continue;
        }

        // Label definition: `ident:`
        if input.peek(Ident) && input.peek2(Token![:]) {
            let label: Ident = input.parse()?;
            input.parse::<Token![:]>()?;
            items.push(AsmItem::Label(label));
            continue;
        }

        // Instruction statement: `mnemonic [operands] [;]`
        let mnemonic: Ident = input.parse()?;
        let name = mnemonic.to_string();

        let operands = if input.is_empty() || input.peek(Token![;]) {
            Vec::new()
        } else if matches!(name.as_str(), "lqd" | "stqd") {
            parse_mem_or_exprs(input)?
        } else {
            parse_expr_list(input)?
        };

        if !input.is_empty() {
            input.parse::<Token![;]>()?;
        }

        items.push(AsmItem::Insn(InsnStmt { mnemonic, operands }));
    }
    Ok(items)
}

/// Parses `rt, disp(ra)` OR `rt, ra, disp` for `lqd` / `stqd`, normalizing to `[rt, ra, disp]`.
fn parse_mem_or_exprs(input: ParseStream<'_>) -> Result<Vec<Expr>> {
    let rt: Expr = input.parse()?;
    input.parse::<Token![,]>()?;

    // Check if the second operand is `disp(ra)` (an optional `-` followed by an
    // integer literal and immediately `(ra)`).
    let fork = input.fork();
    let is_disp_form = {
        if fork.peek(Token![-]) {
            let _ = fork.parse::<Token![-]>();
        }
        fork.parse::<syn::LitInt>().is_ok() && fork.peek(syn::token::Paren)
    };

    if is_disp_form {
        let disp: Expr = if input.peek(Token![-]) {
            let minus: Token![-] = input.parse()?;
            let lit: syn::LitInt = input.parse()?;
            syn::parse_quote!(#minus #lit)
        } else {
            let lit: syn::LitInt = input.parse()?;
            syn::parse_quote!(#lit)
        };
        let content;
        parenthesized!(content in input);
        let ra: Expr = content.parse()?;
        if !content.is_empty() {
            return Err(content.error("unexpected tokens inside `(ra)`"));
        }
        Ok(vec![rt, ra, disp])
    } else {
        let mut exprs = vec![rt];
        loop {
            exprs.push(input.parse::<Expr>()?);
            if input.peek(Token![,]) {
                input.parse::<Token![,]>()?;
            } else {
                break;
            }
        }
        Ok(exprs)
    }
}

fn parse_expr_list(input: ParseStream<'_>) -> Result<Vec<Expr>> {
    let mut exprs = Vec::new();
    while !input.is_empty() && !input.peek(Token![;]) {
        exprs.push(input.parse::<Expr>()?);
        if input.peek(Token![,]) {
            input.parse::<Token![,]>()?;
        } else {
            break;
        }
    }
    Ok(exprs)
}

#[derive(Clone, Copy)]
enum Arity {
    Zero,
    One,
    OneTarget,
    Two,
    TwoTarget,
    Three,
    Four,
    Six,
}

fn lookup_mnemonic(name: &str) -> Option<Arity> {
    use Arity::{Four, One, OneTarget, Six, Three, Two, TwoTarget, Zero};
    match name {
        // 0-operand control & directives
        "nop" | "lnop" | "sync" | "dsync" | "align_16" => Some(Zero),

        // 1-operand control & indirect branch
        "stop" | "bi" | "emit_raw" => Some(One),

        // 1-operand branch target
        "br" | "bra" => Some(OneTarget),

        // 2-operand immediates, unary RR, moves, channels, indirect branches, DMA wait
        "il" | "ilh" | "ilhu" | "iohl" | "ila" | "fsmbi" | "li32" | "clz" | "cntb" | "xsbh"
        | "xshw" | "mov" | "frest" | "frsqest" | "bisl" | "biz" | "binz" | "rdch" | "rchcnt"
        | "wrch" | "mfc_wait_tag" => Some(Two),

        // 2-operand register + branch/memory target
        "lqa" | "stqa" | "lqr" | "stqr" | "brsl" | "brasl" | "brz" | "brnz" | "brhz" | "brhnz" => {
            Some(TwoTarget)
        }

        // 3-operand RR / RI7 / RI8 / RI10
        "stopd" | "lqd" | "stqd" | "lqx" | "stqx" | "a" | "ah" | "ai" | "ahi" | "sf" | "sfh"
        | "sfi" | "sfhi" | "mpy" | "mpyu" | "mpyh" | "mpyhh" | "mpyhha" | "mpyi" | "mpyui"
        | "and" | "andc" | "andi" | "or" | "orc" | "ori" | "xor" | "xori" | "nand" | "nor"
        | "eqv" | "shl" | "shli" | "rot" | "roti" | "rotm" | "rotmi" | "rotma" | "rotmai"
        | "rotqby" | "rotqbyi" | "shlqbyi" | "ceq" | "ceqi" | "cgt" | "cgti" | "clgt" | "clgti"
        | "fa" | "fs" | "fm" | "dfa" | "dfs" | "dfm" | "fceq" | "fcgt" | "fi" | "csflt"
        | "cuflt" | "cflts" | "cfltu" => Some(Three),

        // 4-operand RRR
        "mpya" | "shufb" | "selb" | "fma" | "fms" | "fnms" => Some(Four),

        // 6-operand MFC DMA pseudo-instruction
        "mfc_dma" => Some(Six),

        _ => None,
    }
}

fn resolve_target(expr: &Expr, labels: &HashMap<String, Ident>) -> TokenStream {
    if let Expr::Path(ep) = expr {
        if ep.qself.is_none() && ep.path.leading_colon.is_none() && ep.path.segments.len() == 1 {
            let seg = &ep.path.segments[0];
            if seg.arguments.is_empty() {
                if let Some(lbl_ident) = labels.get(&seg.ident.to_string()) {
                    return quote!(#lbl_ident);
                }
            }
        }
    }
    quote!(#expr)
}

fn expected_count_error(span: Span, name: &str, expected: usize, got: usize) -> syn::Error {
    syn::Error::new(
        span,
        format!("SPU instruction `{name}` expects {expected} operand(s), got {got}"),
    )
}

pub fn expand(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    let parsed = match syn::parse::<SpuAsmInput>(input) {
        Ok(v) => v,
        Err(e) => return e.to_compile_error().into(),
    };

    // Pass 1: collect all label definitions and check for duplicates.
    let mut label_map: HashMap<String, Ident> = HashMap::new();
    let mut label_decls: Vec<TokenStream> = Vec::new();
    for item in &parsed.items {
        if let AsmItem::Label(ident) = item {
            let key = ident.to_string();
            if label_map.contains_key(&key) {
                return syn::Error::new(
                    ident.span(),
                    format!("duplicate SPU label `{key}`"),
                )
                .to_compile_error()
                .into();
            }
            let var = format_ident!("__ps3_spu_lbl_{}", ident, span = ident.span());
            label_decls.push(quote! {
                let #var = __ps3_spu_asm.create_label();
            });
            label_map.insert(key, var);
        }
    }

    // Pass 2: emit label bindings and instruction method calls.
    let mut stmts: Vec<TokenStream> = Vec::new();
    for item in &parsed.items {
        match item {
            AsmItem::Label(ident) => {
                let var = &label_map[&ident.to_string()];
                stmts.push(quote! {
                    __ps3_spu_asm.bind_label(#var);
                });
            }
            AsmItem::Insn(insn) => {
                let mnem = &insn.mnemonic;
                let name = mnem.to_string();
                let Some(arity) = lookup_mnemonic(&name) else {
                    return syn::Error::new(
                        mnem.span(),
                        format!("unknown SPU instruction `{name}`"),
                    )
                    .to_compile_error()
                    .into();
                };

                let ops = &insn.operands;
                let call = match arity {
                    Arity::Zero => {
                        if !ops.is_empty() {
                            return expected_count_error(mnem.span(), &name, 0, ops.len())
                                .to_compile_error()
                                .into();
                        }
                        quote! { __ps3_spu_asm.#mnem(); }
                    }
                    Arity::One => {
                        if ops.len() != 1 {
                            return expected_count_error(mnem.span(), &name, 1, ops.len())
                                .to_compile_error()
                                .into();
                        }
                        let a = &ops[0];
                        quote! { __ps3_spu_asm.#mnem(#a); }
                    }
                    Arity::OneTarget => {
                        if ops.len() != 1 {
                            return expected_count_error(mnem.span(), &name, 1, ops.len())
                                .to_compile_error()
                                .into();
                        }
                        let target = resolve_target(&ops[0], &label_map);
                        quote! { __ps3_spu_asm.#mnem(#target); }
                    }
                    Arity::Two => {
                        if ops.len() != 2 {
                            return expected_count_error(mnem.span(), &name, 2, ops.len())
                                .to_compile_error()
                                .into();
                        }
                        let (a, b) = (&ops[0], &ops[1]);
                        quote! { __ps3_spu_asm.#mnem(#a, #b); }
                    }
                    Arity::TwoTarget => {
                        if ops.len() != 2 {
                            return expected_count_error(mnem.span(), &name, 2, ops.len())
                                .to_compile_error()
                                .into();
                        }
                        let a = &ops[0];
                        let target = resolve_target(&ops[1], &label_map);
                        quote! { __ps3_spu_asm.#mnem(#a, #target); }
                    }
                    Arity::Three => {
                        if ops.len() != 3 {
                            return expected_count_error(mnem.span(), &name, 3, ops.len())
                                .to_compile_error()
                                .into();
                        }
                        let (a, b, c) = (&ops[0], &ops[1], &ops[2]);
                        quote! { __ps3_spu_asm.#mnem(#a, #b, #c); }
                    }
                    Arity::Four => {
                        if ops.len() != 4 {
                            return expected_count_error(mnem.span(), &name, 4, ops.len())
                                .to_compile_error()
                                .into();
                        }
                        let (a, b, c, d) = (&ops[0], &ops[1], &ops[2], &ops[3]);
                        quote! { __ps3_spu_asm.#mnem(#a, #b, #c, #d); }
                    }
                    Arity::Six => {
                        if ops.len() != 6 {
                            return expected_count_error(mnem.span(), &name, 6, ops.len())
                                .to_compile_error()
                                .into();
                        }
                        let (a, b, c, d, e, f) =
                            (&ops[0], &ops[1], &ops[2], &ops[3], &ops[4], &ops[5]);
                        quote! { __ps3_spu_asm.#mnem(#a, #b, #c, #d, #e, #f); }
                    }
                };
                stmts.push(call);
            }
        }
    }

    let asm_expr = &parsed.asm_expr;
    let expanded = quote! {
        {
            let __ps3_spu_asm = &mut (#asm_expr);
            #(#label_decls)*
            #(#stmts)*
        }
    };

    expanded.into()
}

// ---------------------------------------------------------------------------
// Compile-time SPU assembler (`spu_program! { ... } -> [u8; N]`)
// ---------------------------------------------------------------------------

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

fn eval_int(expr: &Expr) -> Result<i64> {
    match expr {
        Expr::Lit(el) => {
            if let Lit::Int(lit) = &el.lit {
                lit.base10_parse::<i64>()
            } else {
                Err(syn::Error::new(expr.span(), "expected integer literal"))
            }
        }
        Expr::Unary(eu) if matches!(eu.op, UnOp::Neg(_)) => {
            if let Expr::Lit(el) = &*eu.expr {
                if let Lit::Int(lit) = &el.lit {
                    let s = format!("-{}", lit.base10_digits());
                    return s
                        .parse::<i64>()
                        .map_err(|e| syn::Error::new(expr.span(), e));
                }
            }
            eval_int(&eu.expr).map(|v| -v)
        }
        Expr::Paren(ep) => eval_int(&ep.expr),
        _ => Err(syn::Error::new(
            expr.span(),
            "`spu_program!` requires compile-time integer literals for immediates",
        )),
    }
}

fn eval_reg(expr: &Expr) -> Result<Reg> {
    if let Some(ident) = bare_ident(expr) {
        let s = ident.to_string();
        if s == "lr" {
            return Ok(Reg::new(0));
        }
        if s == "sp" {
            return Ok(Reg::new(1));
        }
        if let Some(rest) = s.strip_prefix('r') {
            if let Ok(idx) = rest.parse::<u8>() {
                if idx < 128 {
                    return Ok(Reg::new(idx));
                }
            }
        }
        return Err(syn::Error::new(
            ident.span(),
            format!("invalid SPU register `{s}` (expected `r0`..`r127`, `lr`, `sp`, or 0..127)"),
        ));
    }

    let idx = eval_int(expr)?;
    if !(0..128).contains(&idx) {
        return Err(syn::Error::new(
            expr.span(),
            format!("SPU register index {idx} out of range (expected 0..128)"),
        ));
    }
    Ok(Reg::new(idx as u8))
}

fn eval_channel(expr: &Expr) -> Result<Channel> {
    if let Some(ident) = bare_ident(expr) {
        use ps3_spu_asm::channels::*;
        let ch = match ident.to_string().as_str() {
            "SPU_RdEventStat" => SPU_RdEventStat,
            "SPU_WrEventMask" => SPU_WrEventMask,
            "SPU_WrEventAck" => SPU_WrEventAck,
            "SPU_RdSigNotify1" => SPU_RdSigNotify1,
            "SPU_RdSigNotify2" => SPU_RdSigNotify2,
            "SPU_WrDec" => SPU_WrDec,
            "SPU_RdDec" => SPU_RdDec,
            "MFC_WrMSSyncReq" => MFC_WrMSSyncReq,
            "SPU_RdEventMask" => SPU_RdEventMask,
            "MFC_RdTagMask" => MFC_RdTagMask,
            "SPU_RdMachStat" => SPU_RdMachStat,
            "SPU_WrSRR0" => SPU_WrSRR0,
            "SPU_RdSRR0" => SPU_RdSRR0,
            "MFC_LSA" => MFC_LSA,
            "MFC_EAH" => MFC_EAH,
            "MFC_EAL" => MFC_EAL,
            "MFC_Size" => MFC_Size,
            "MFC_TagID" => MFC_TagID,
            "MFC_Cmd" => MFC_Cmd,
            "MFC_WrTagMask" => MFC_WrTagMask,
            "MFC_WrTagUpdate" => MFC_WrTagUpdate,
            "MFC_RdTagStat" => MFC_RdTagStat,
            "MFC_RdListStallStat" => MFC_RdListStallStat,
            "MFC_WrListStallAck" => MFC_WrListStallAck,
            "MFC_RdAtomicStat" => MFC_RdAtomicStat,
            "SPU_WrOutMbox" => SPU_WrOutMbox,
            "SPU_RdInMbox" => SPU_RdInMbox,
            "SPU_WrOutIntrMbox" => SPU_WrOutIntrMbox,
            other => {
                return Err(syn::Error::new(
                    ident.span(),
                    format!("unknown SPU channel `{other}`"),
                ));
            }
        };
        return Ok(ch);
    }

    let idx = eval_int(expr)?;
    if !(0..128).contains(&idx) {
        return Err(syn::Error::new(
            expr.span(),
            format!("SPU channel index {idx} out of range (expected 0..128)"),
        ));
    }
    Ok(Channel::new(idx as u8))
}

fn eval_target(expr: &Expr, labels: &HashMap<String, Label>) -> Result<Target> {
    if let Some(ident) = bare_ident(expr) {
        let name = ident.to_string();
        return labels.get(&name).copied().map(Target::Label).ok_or_else(|| {
            syn::Error::new(
                ident.span(),
                format!("unknown SPU label `{name}` in `spu_program!`"),
            )
        });
    }
    let val = eval_int(expr)?;
    let offset = i32::try_from(val)
        .map_err(|_| syn::Error::new(expr.span(), "target offset out of i32 range"))?;
    if offset & 3 != 0 {
        return Err(syn::Error::new(
            expr.span(),
            format!("SPU target offset {offset} must be 4-byte aligned"),
        ));
    }
    Ok(Target::Offset(offset))
}

fn eval_i8(expr: &Expr) -> Result<i8> {
    let v = eval_int(expr)?;
    i8::try_from(v).map_err(|_| syn::Error::new(expr.span(), format!("immediate {v} out of i8 range")))
}

fn eval_u8(expr: &Expr) -> Result<u8> {
    let v = eval_int(expr)?;
    u8::try_from(v).map_err(|_| syn::Error::new(expr.span(), format!("immediate {v} out of u8 range")))
}

fn eval_i16(expr: &Expr) -> Result<i16> {
    let v = eval_int(expr)?;
    i16::try_from(v)
        .map_err(|_| syn::Error::new(expr.span(), format!("immediate {v} out of i16 range")))
}

fn eval_u16(expr: &Expr) -> Result<u16> {
    let v = eval_int(expr)?;
    u16::try_from(v)
        .map_err(|_| syn::Error::new(expr.span(), format!("immediate {v} out of u16 range")))
}

fn eval_u32(expr: &Expr) -> Result<u32> {
    let v = eval_int(expr)?;
    u32::try_from(v)
        .map_err(|_| syn::Error::new(expr.span(), format!("immediate {v} out of u32 range")))
}

fn eval_disp16(expr: &Expr) -> Result<i16> {
    let d = eval_i16(expr)?;
    if d & 0xF != 0 {
        return Err(syn::Error::new(
            expr.span(),
            format!("SPU `lqd`/`stqd` displacement {d} must be 16-byte aligned"),
        ));
    }
    Ok(d)
}

#[allow(clippy::too_many_lines)]
fn emit_const_insn(
    asm: &mut SpuAsm,
    insn: &InsnStmt,
    labels: &HashMap<String, Label>,
) -> Result<()> {
    let mnem = &insn.mnemonic;
    let name = mnem.to_string();
    let ops = &insn.operands;

    let Some(arity) = lookup_mnemonic(&name) else {
        return Err(syn::Error::new(
            mnem.span(),
            format!("unknown SPU instruction `{name}`"),
        ));
    };

    let expected = match arity {
        Arity::Zero => 0,
        Arity::One | Arity::OneTarget => 1,
        Arity::Two | Arity::TwoTarget => 2,
        Arity::Three => 3,
        Arity::Four => 4,
        Arity::Six => 6,
    };
    if ops.len() != expected {
        return Err(expected_count_error(mnem.span(), &name, expected, ops.len()));
    }

    match name.as_str() {
        // 0-operand
        "nop" => {
            asm.nop();
        }
        "lnop" => {
            asm.lnop();
        }
        "sync" => {
            asm.sync();
        }
        "dsync" => {
            asm.dsync();
        }
        "align_16" => {
            asm.align_16();
        }

        // 1-operand
        "stop" => {
            let sig = eval_u16(&ops[0])?;
            if sig > 0x3FFF {
                return Err(syn::Error::new(
                    ops[0].span(),
                    format!("`stop` signal {sig:#X} exceeds 14-bit max (0x3FFF)"),
                ));
            }
            asm.stop(sig);
        }
        "bi" => {
            asm.bi(eval_reg(&ops[0])?);
        }
        "emit_raw" => {
            asm.emit_raw(eval_u32(&ops[0])?);
        }
        "br" => {
            asm.br(eval_target(&ops[0], labels)?);
        }
        "bra" => {
            asm.bra(eval_target(&ops[0], labels)?);
        }

        // 2-operand
        "il" => {
            asm.il(eval_reg(&ops[0])?, eval_i16(&ops[1])?);
        }
        "ilh" => {
            asm.ilh(eval_reg(&ops[0])?, eval_u16(&ops[1])?);
        }
        "ilhu" => {
            asm.ilhu(eval_reg(&ops[0])?, eval_u16(&ops[1])?);
        }
        "iohl" => {
            asm.iohl(eval_reg(&ops[0])?, eval_u16(&ops[1])?);
        }
        "ila" => {
            let imm = eval_u32(&ops[1])?;
            if imm > 0x3_FFFF {
                return Err(syn::Error::new(
                    ops[1].span(),
                    format!("`ila` immediate {imm:#X} exceeds 18-bit max (0x3FFFF)"),
                ));
            }
            asm.ila(eval_reg(&ops[0])?, imm);
        }
        "fsmbi" => {
            asm.fsmbi(eval_reg(&ops[0])?, eval_u16(&ops[1])?);
        }
        "li32" => {
            asm.li32(eval_reg(&ops[0])?, eval_u32(&ops[1])?);
        }
        "clz" => {
            asm.clz(eval_reg(&ops[0])?, eval_reg(&ops[1])?);
        }
        "cntb" => {
            asm.cntb(eval_reg(&ops[0])?, eval_reg(&ops[1])?);
        }
        "xsbh" => {
            asm.xsbh(eval_reg(&ops[0])?, eval_reg(&ops[1])?);
        }
        "xshw" => {
            asm.xshw(eval_reg(&ops[0])?, eval_reg(&ops[1])?);
        }
        "mov" => {
            asm.mov(eval_reg(&ops[0])?, eval_reg(&ops[1])?);
        }
        "frest" => {
            asm.frest(eval_reg(&ops[0])?, eval_reg(&ops[1])?);
        }
        "frsqest" => {
            asm.frsqest(eval_reg(&ops[0])?, eval_reg(&ops[1])?);
        }
        "bisl" => {
            asm.bisl(eval_reg(&ops[0])?, eval_reg(&ops[1])?);
        }
        "biz" => {
            asm.biz(eval_reg(&ops[0])?, eval_reg(&ops[1])?);
        }
        "binz" => {
            asm.binz(eval_reg(&ops[0])?, eval_reg(&ops[1])?);
        }
        "rdch" => {
            asm.rdch(eval_reg(&ops[0])?, eval_channel(&ops[1])?);
        }
        "rchcnt" => {
            asm.rchcnt(eval_reg(&ops[0])?, eval_channel(&ops[1])?);
        }
        "wrch" => {
            asm.wrch(eval_channel(&ops[0])?, eval_reg(&ops[1])?);
        }
        "mfc_wait_tag" => {
            asm.mfc_wait_tag(eval_reg(&ops[0])?, eval_reg(&ops[1])?);
        }
        "lqa" => {
            asm.lqa(eval_reg(&ops[0])?, eval_target(&ops[1], labels)?);
        }
        "stqa" => {
            asm.stqa(eval_reg(&ops[0])?, eval_target(&ops[1], labels)?);
        }
        "lqr" => {
            asm.lqr(eval_reg(&ops[0])?, eval_target(&ops[1], labels)?);
        }
        "stqr" => {
            asm.stqr(eval_reg(&ops[0])?, eval_target(&ops[1], labels)?);
        }
        "brsl" => {
            asm.brsl(eval_reg(&ops[0])?, eval_target(&ops[1], labels)?);
        }
        "brasl" => {
            asm.brasl(eval_reg(&ops[0])?, eval_target(&ops[1], labels)?);
        }
        "brz" => {
            asm.brz(eval_reg(&ops[0])?, eval_target(&ops[1], labels)?);
        }
        "brnz" => {
            asm.brnz(eval_reg(&ops[0])?, eval_target(&ops[1], labels)?);
        }
        "brhz" => {
            asm.brhz(eval_reg(&ops[0])?, eval_target(&ops[1], labels)?);
        }
        "brhnz" => {
            asm.brhnz(eval_reg(&ops[0])?, eval_target(&ops[1], labels)?);
        }

        // 3-operand
        "stopd" => {
            asm.stopd(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_reg(&ops[2])?);
        }
        "lqd" => {
            asm.lqd(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_disp16(&ops[2])?);
        }
        "stqd" => {
            asm.stqd(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_disp16(&ops[2])?);
        }
        "lqx" => {
            asm.lqx(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_reg(&ops[2])?);
        }
        "stqx" => {
            asm.stqx(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_reg(&ops[2])?);
        }
        "a" => {
            asm.a(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_reg(&ops[2])?);
        }
        "ah" => {
            asm.ah(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_reg(&ops[2])?);
        }
        "ai" => {
            asm.ai(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_i16(&ops[2])?);
        }
        "ahi" => {
            asm.ahi(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_i16(&ops[2])?);
        }
        "sf" => {
            asm.sf(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_reg(&ops[2])?);
        }
        "sfh" => {
            asm.sfh(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_reg(&ops[2])?);
        }
        "sfi" => {
            asm.sfi(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_i16(&ops[2])?);
        }
        "sfhi" => {
            asm.sfhi(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_i16(&ops[2])?);
        }
        "mpy" => {
            asm.mpy(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_reg(&ops[2])?);
        }
        "mpyu" => {
            asm.mpyu(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_reg(&ops[2])?);
        }
        "mpyh" => {
            asm.mpyh(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_reg(&ops[2])?);
        }
        "mpyhh" => {
            asm.mpyhh(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_reg(&ops[2])?);
        }
        "mpyhha" => {
            asm.mpyhha(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_reg(&ops[2])?);
        }
        "mpyi" => {
            asm.mpyi(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_i16(&ops[2])?);
        }
        "mpyui" => {
            asm.mpyui(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_i16(&ops[2])?);
        }
        "and" => {
            asm.and(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_reg(&ops[2])?);
        }
        "andc" => {
            asm.andc(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_reg(&ops[2])?);
        }
        "andi" => {
            asm.andi(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_i16(&ops[2])?);
        }
        "or" => {
            asm.or(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_reg(&ops[2])?);
        }
        "orc" => {
            asm.orc(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_reg(&ops[2])?);
        }
        "ori" => {
            asm.ori(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_i16(&ops[2])?);
        }
        "xor" => {
            asm.xor(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_reg(&ops[2])?);
        }
        "xori" => {
            asm.xori(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_i16(&ops[2])?);
        }
        "nand" => {
            asm.nand(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_reg(&ops[2])?);
        }
        "nor" => {
            asm.nor(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_reg(&ops[2])?);
        }
        "eqv" => {
            asm.eqv(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_reg(&ops[2])?);
        }
        "shl" => {
            asm.shl(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_reg(&ops[2])?);
        }
        "shli" => {
            asm.shli(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_i8(&ops[2])?);
        }
        "rot" => {
            asm.rot(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_reg(&ops[2])?);
        }
        "roti" => {
            asm.roti(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_i8(&ops[2])?);
        }
        "rotm" => {
            asm.rotm(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_reg(&ops[2])?);
        }
        "rotmi" => {
            asm.rotmi(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_i8(&ops[2])?);
        }
        "rotma" => {
            asm.rotma(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_reg(&ops[2])?);
        }
        "rotmai" => {
            asm.rotmai(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_i8(&ops[2])?);
        }
        "rotqby" => {
            asm.rotqby(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_reg(&ops[2])?);
        }
        "rotqbyi" => {
            asm.rotqbyi(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_i8(&ops[2])?);
        }
        "shlqbyi" => {
            asm.shlqbyi(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_i8(&ops[2])?);
        }
        "ceq" => {
            asm.ceq(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_reg(&ops[2])?);
        }
        "ceqi" => {
            asm.ceqi(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_i16(&ops[2])?);
        }
        "cgt" => {
            asm.cgt(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_reg(&ops[2])?);
        }
        "cgti" => {
            asm.cgti(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_i16(&ops[2])?);
        }
        "clgt" => {
            asm.clgt(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_reg(&ops[2])?);
        }
        "clgti" => {
            asm.clgti(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_i16(&ops[2])?);
        }
        "fa" => {
            asm.fa(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_reg(&ops[2])?);
        }
        "fs" => {
            asm.fs(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_reg(&ops[2])?);
        }
        "fm" => {
            asm.fm(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_reg(&ops[2])?);
        }
        "dfa" => {
            asm.dfa(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_reg(&ops[2])?);
        }
        "dfs" => {
            asm.dfs(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_reg(&ops[2])?);
        }
        "dfm" => {
            asm.dfm(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_reg(&ops[2])?);
        }
        "fceq" => {
            asm.fceq(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_reg(&ops[2])?);
        }
        "fcgt" => {
            asm.fcgt(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_reg(&ops[2])?);
        }
        "fi" => {
            asm.fi(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_reg(&ops[2])?);
        }
        "csflt" => {
            asm.csflt(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_u8(&ops[2])?);
        }
        "cuflt" => {
            asm.cuflt(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_u8(&ops[2])?);
        }
        "cflts" => {
            asm.cflts(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_u8(&ops[2])?);
        }
        "cfltu" => {
            asm.cfltu(eval_reg(&ops[0])?, eval_reg(&ops[1])?, eval_u8(&ops[2])?);
        }

        // 4-operand
        "mpya" => {
            asm.mpya(
                eval_reg(&ops[0])?,
                eval_reg(&ops[1])?,
                eval_reg(&ops[2])?,
                eval_reg(&ops[3])?,
            );
        }
        "shufb" => {
            asm.shufb(
                eval_reg(&ops[0])?,
                eval_reg(&ops[1])?,
                eval_reg(&ops[2])?,
                eval_reg(&ops[3])?,
            );
        }
        "selb" => {
            asm.selb(
                eval_reg(&ops[0])?,
                eval_reg(&ops[1])?,
                eval_reg(&ops[2])?,
                eval_reg(&ops[3])?,
            );
        }
        "fma" => {
            asm.fma(
                eval_reg(&ops[0])?,
                eval_reg(&ops[1])?,
                eval_reg(&ops[2])?,
                eval_reg(&ops[3])?,
            );
        }
        "fms" => {
            asm.fms(
                eval_reg(&ops[0])?,
                eval_reg(&ops[1])?,
                eval_reg(&ops[2])?,
                eval_reg(&ops[3])?,
            );
        }
        "fnms" => {
            asm.fnms(
                eval_reg(&ops[0])?,
                eval_reg(&ops[1])?,
                eval_reg(&ops[2])?,
                eval_reg(&ops[3])?,
            );
        }

        // 6-operand
        "mfc_dma" => {
            asm.mfc_dma(
                eval_reg(&ops[0])?,
                eval_reg(&ops[1])?,
                eval_reg(&ops[2])?,
                eval_reg(&ops[3])?,
                eval_reg(&ops[4])?,
                eval_reg(&ops[5])?,
            );
        }

        _ => unreachable!(),
    }

    Ok(())
}

pub fn expand_const(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    let parsed = match syn::parse::<SpuProgramInput>(input) {
        Ok(v) => v,
        Err(e) => return e.to_compile_error().into(),
    };

    let mut asm = SpuAsm::new();
    let mut label_map: HashMap<String, Label> = HashMap::new();

    for item in &parsed.items {
        if let AsmItem::Label(ident) = item {
            let key = ident.to_string();
            if label_map.contains_key(&key) {
                return syn::Error::new(ident.span(), format!("duplicate SPU label `{key}`"))
                    .to_compile_error()
                    .into();
            }
            label_map.insert(key, asm.create_label());
        }
    }

    for item in &parsed.items {
        match item {
            AsmItem::Label(ident) => {
                asm.bind_label(label_map[&ident.to_string()]);
            }
            AsmItem::Insn(insn) => {
                if let Err(e) = emit_const_insn(&mut asm, insn, &label_map) {
                    return e.to_compile_error().into();
                }
            }
        }
    }

    let bytes = match asm.try_finish() {
        Ok(b) => b,
        Err(e) => {
            return syn::Error::new(Span::call_site(), e.to_string())
                .to_compile_error()
                .into();
        }
    };

    quote! { [#(#bytes),*] }.into()
}
