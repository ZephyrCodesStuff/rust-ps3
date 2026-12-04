//! Naga-based WGSL to NV40/RSX Vertex & Fragment Program compiler.
//!
//! Compiles WGSL shaders at macro-expansion time using `naga` (host-only) into
//! native [`ps3_rsx_asm::CompiledVp`] / [`ps3_rsx_asm::CompiledFp`] constants.

use std::collections::HashMap;
use std::path::PathBuf;

use naga::{
    BinaryOperator, Binding, BuiltIn, Expression, Function, Handle, ImageDimension, Literal,
    LocalVariable, MathFunction, Module, ScalarKind, ShaderStage, Statement, SwizzleComponent,
    Type, TypeInner, UnaryOperator, VectorSize,
};
use proc_macro::TokenStream;
use ps3_rsx_asm::{FpAsm, FpOp, FpReg, FpSrc, Swizzle, VpAsm, VpDst, VpSrc, VpVecOp, WriteMask};
use quote::quote;
use syn::parse::{Parse, ParseStream};
use syn::{Ident, LitInt, LitStr, Token};

// ---------------------------------------------------------------------------
// Macro argument parsing
// ---------------------------------------------------------------------------

struct WgslMacroArgs {
    source: ShaderSource,
    entry: Option<String>,
    const_base: u16,
}

enum ShaderSource {
    Inline(String),
    Include { rel_path: String },
}

impl Parse for WgslMacroArgs {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let mut entry = None;
        let mut const_base = 0u16;

        while input.peek(Ident) {
            let key: Ident = input.parse()?;
            if key == "include" {
                let path: LitStr = input.parse()?;
                if !input.is_empty() {
                    let _: Option<Token![,]> = input.parse()?;
                }
                return Ok(Self {
                    source: ShaderSource::Include {
                        rel_path: path.value(),
                    },
                    entry,
                    const_base,
                });
            }
            let _: Token![=] = input.parse()?;
            if key == "entry" {
                let val: LitStr = input.parse()?;
                entry = Some(val.value());
            } else if key == "const_base" {
                let val: LitInt = input.parse()?;
                const_base = val.base10_parse::<u16>()?;
            } else {
                return Err(syn::Error::new_spanned(
                    key,
                    "expected `entry`, `const_base`, or `include`",
                ));
            }
            let _: Token![,] = input.parse()?;
        }

        let lit: LitStr = input.parse()?;
        if !input.is_empty() {
            let _: Option<Token![,]> = input.parse()?;
        }
        Ok(Self {
            source: ShaderSource::Inline(lit.value()),
            entry,
            const_base,
        })
    }
}

fn load_source(src: &ShaderSource) -> Result<(String, Option<String>), String> {
    match src {
        ShaderSource::Inline(s) => Ok((s.clone(), None)),
        ShaderSource::Include { rel_path } => {
            let manifest_dir = std::env::var("CARGO_MANIFEST_DIR")
                .map_err(|_| "CARGO_MANIFEST_DIR is not set".to_string())?;
            let full_path = PathBuf::from(&manifest_dir).join(rel_path);
            let contents = std::fs::read_to_string(&full_path)
                .map_err(|e| format!("failed to read WGSL file {}: {e}", full_path.display()))?;
            Ok((contents, Some(full_path.to_string_lossy().into_owned())))
        }
    }
}

fn parse_and_validate(src: &str) -> Result<Module, String> {
    let module = naga::front::wgsl::parse_str(src)
        .map_err(|err| format!("WGSL parse error:\n{}", err.emit_to_string(src)))?;
    let mut validator = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    );
    validator
        .validate(&module)
        .map_err(|err| format!("WGSL validation error:\n{}", err.emit_to_string(src)))?;
    Ok(module)
}

fn find_entry_point<'a>(
    module: &'a Module,
    stage: ShaderStage,
    name: Option<&str>,
) -> Result<&'a Function, String> {
    let matches: Vec<_> = module
        .entry_points
        .iter()
        .filter(|ep| ep.stage == stage && name.is_none_or(|n| ep.name == n))
        .collect();
    match matches.as_slice() {
        [ep] => Ok(&ep.function),
        [] => Err(format!(
            "no {stage:?} entry point found{}",
            name.map_or_else(String::new, |n| format!(" named `{n}`"))
        )),
        _ => Err(format!(
            "multiple {stage:?} entry points found; specify `entry = \"...\"`"
        )),
    }
}

// ---------------------------------------------------------------------------
// Proc-macro entry points
// ---------------------------------------------------------------------------

pub fn expand_vp(input: TokenStream) -> TokenStream {
    let args = syn::parse_macro_input!(input as WgslMacroArgs);
    let (source, tracked_path) = match load_source(&args.source) {
        Ok(v) => v,
        Err(msg) => {
            return syn::Error::new(proc_macro2::Span::call_site(), msg)
                .to_compile_error()
                .into();
        }
    };
    let compiled = match compile_wgsl_vp(&source, args.entry.as_deref(), args.const_base) {
        Ok(v) => v,
        Err(msg) => {
            return syn::Error::new(proc_macro2::Span::call_site(), msg)
                .to_compile_error()
                .into();
        }
    };

    let words = compiled.words;
    let insn_count = compiled.instruction_count;
    let in_mask = compiled.attribute_input_mask;
    let out_mask = compiled.attribute_output_mask;
    let regs = compiled.registers;
    let track = tracked_path.map(|p| quote! { const _: &str = include_str!(#p); });

    quote! {{
        #track
        CompiledVp {
            words: [#(#words),*],
            instruction_count: #insn_count,
            attribute_input_mask: #in_mask,
            attribute_output_mask: #out_mask,
            registers: #regs,
        }
    }}
    .into()
}

pub fn expand_fp(input: TokenStream) -> TokenStream {
    let args = syn::parse_macro_input!(input as WgslMacroArgs);
    let (source, tracked_path) = match load_source(&args.source) {
        Ok(v) => v,
        Err(msg) => {
            return syn::Error::new(proc_macro2::Span::call_site(), msg)
                .to_compile_error()
                .into();
        }
    };
    let compiled = match compile_wgsl_fp(&source, args.entry.as_deref()) {
        Ok(v) => v,
        Err(msg) => {
            return syn::Error::new(proc_macro2::Span::call_site(), msg)
                .to_compile_error()
                .into();
        }
    };

    let words = compiled.words;
    let in_mask = compiled.attribute_input_mask;
    let texcoords = compiled.texcoords;
    let texcoords_2d = compiled.texcoords_2d;
    let control = compiled.control;
    let regs = compiled.registers;
    let track = tracked_path.map(|p| quote! { const _: &str = include_str!(#p); });

    quote! {{
        #track
        CompiledFp {
            words: [#(#words),*],
            attribute_input_mask: #in_mask,
            texcoords: #texcoords,
            texcoords_2d: #texcoords_2d,
            texcoords_centroid: 0u16,
            control: #control,
            registers: #regs,
        }
    }}
    .into()
}

// ---------------------------------------------------------------------------
// Shared compiler output structs & helpers
// ---------------------------------------------------------------------------

pub struct VpOutput {
    pub words: Vec<u32>,
    pub instruction_count: u16,
    pub attribute_input_mask: u16,
    pub attribute_output_mask: u32,
    pub registers: u8,
}

pub struct FpOutput {
    pub words: Vec<u32>,
    pub attribute_input_mask: u32,
    pub texcoords: u16,
    pub texcoords_2d: u16,
    pub control: u32,
    pub registers: u8,
}

const fn vec_size_u8(size: VectorSize) -> u8 {
    match size {
        VectorSize::Bi => 2,
        VectorSize::Tri => 3,
        VectorSize::Quad => 4,
    }
}

const fn swz_comp_u8(c: SwizzleComponent) -> u8 {
    match c {
        SwizzleComponent::X => 0,
        SwizzleComponent::Y => 1,
        SwizzleComponent::Z => 2,
        SwizzleComponent::W => 3,
    }
}

fn literal_to_f32(lit: Literal) -> Result<f32, String> {
    match lit {
        Literal::F32(v) => Ok(v),
        Literal::F64(v) => Ok(v as f32),
        Literal::AbstractFloat(v) => Ok(v as f32),
        Literal::I32(v) => Ok(v as f32),
        Literal::U32(v) => Ok(v as f32),
        Literal::AbstractInt(v) => Ok(v as f32),
        Literal::Bool(b) => Ok(if b { 1.0 } else { 0.0 }),
        other => Err(format!("unsupported WGSL literal: {other:?}")),
    }
}

fn type_vec_width(module: &Module, ty: Handle<Type>) -> Result<u8, String> {
    match &module.types[ty].inner {
        TypeInner::Scalar(_) => Ok(1),
        TypeInner::Vector { size, .. } => Ok(vec_size_u8(*size)),
        other => Err(format!("expected scalar or vector type, got {other:?}")),
    }
}

/// Counts how many 4-float (`vec4`) constant slots a uniform type occupies.
fn uniform_vec4_slots(module: &Module, ty: Handle<Type>) -> Result<u16, String> {
    match &module.types[ty].inner {
        TypeInner::Scalar(_) | TypeInner::Vector { .. } => Ok(1),
        TypeInner::Matrix { columns, .. } => Ok(u16::from(vec_size_u8(*columns))),
        TypeInner::Struct { members, .. } => {
            let mut total = 0u16;
            for m in members {
                total += uniform_vec4_slots(module, m.ty)?;
            }
            Ok(total)
        }
        TypeInner::Array {
            base,
            size: naga::ArraySize::Constant(n),
            ..
        } => Ok(uniform_vec4_slots(module, *base)? * u16::try_from(n.get()).unwrap_or(0)),
        other => Err(format!("unsupported uniform type: {other:?}")),
    }
}

/// Evaluates a Naga constant / `ZeroValue` / `Compose` of constants to up to 4 `f32` lanes.
fn eval_const_vec4(module: &Module, exprs: &naga::Arena<Expression>, h: Handle<Expression>) -> Option<([f32; 4], u8)> {
    match &exprs[h] {
        Expression::Literal(lit) => {
            let v = literal_to_f32(*lit).ok()?;
            Some(([v, v, v, v], 1))
        }
        Expression::Constant(c) => {
            let init = module.constants[*c].init;
            eval_const_vec4(module, &module.global_expressions, init)
        }
        Expression::ZeroValue(ty) => {
            let w = type_vec_width(module, *ty).ok()?;
            Some(([0.0; 4], w))
        }
        Expression::Splat { size, value } => {
            let (v, _) = eval_const_vec4(module, exprs, *value)?;
            Some(([v[0]; 4], vec_size_u8(*size)))
        }
        Expression::Compose { ty, components } => {
            let w = type_vec_width(module, *ty).ok()?;
            let mut out = [0.0f32; 4];
            let mut lane = 0usize;
            for &c in components {
                let (cv, cw) = eval_const_vec4(module, exprs, c)?;
                for &val in cv.iter().take(usize::from(cw)) {
                    if lane < 4 {
                        out[lane] = val;
                        lane += 1;
                    }
                }
            }
            Some((out, w))
        }
        _ => None,
    }
}

// ===========================================================================
// Vertex Program (VP) Lowering
// ===========================================================================

#[derive(Clone, Debug)]
enum VpVal {
    /// A scalar or vector living in a single RSX VP source operand (temp, input, or const).
    Vec {
        src: VpSrc,
        width: u8,
        swz: Swizzle,
        neg: bool,
        abs: bool,
    },
    /// A column-major matrix stored in consecutive constant registers or temp registers.
    Mat {
        cols: Vec<Self>,
        rows: u8,
    },
    /// A struct value (e.g. vertex input or output struct) stored as per-member `VpVal`s.
    Struct {
        fields: Vec<Self>,
    },
}

impl VpVal {
    const fn temp(reg: u8, width: u8) -> Self {
        Self::Vec {
            src: VpSrc::r(reg),
            width,
            swz: Swizzle::XYZW,
            neg: false,
            abs: false,
        }
    }

    const fn input(idx: u8, width: u8) -> Self {
        Self::Vec {
            src: VpSrc::v(idx),
            width,
            swz: Swizzle::XYZW,
            neg: false,
            abs: false,
        }
    }

    const fn uniform(idx: u16, width: u8) -> Self {
        Self::Vec {
            src: VpSrc::c(idx),
            width,
            swz: Swizzle::XYZW,
            neg: false,
            abs: false,
        }
    }

    fn to_src(&self) -> Result<(VpSrc, u8), String> {
        match *self {
            Self::Vec {
                src,
                width,
                swz,
                neg,
                abs,
            } => {
                let mut s = src.swz(swz);
                if neg {
                    s = s.neg();
                }
                if abs {
                    s = s.abs();
                }
                Ok((s, width))
            }
            _ => Err("expected scalar or vector value in VP expression".to_string()),
        }
    }

    const fn width(&self) -> Option<u8> {
        match self {
            Self::Vec { width, .. } => Some(*width),
            _ => None,
        }
    }

    fn with_swz(&self, outer: Swizzle, new_width: u8) -> Result<Self, String> {
        match *self {
            Self::Vec {
                src,
                swz,
                neg,
                abs,
                ..
            } => Ok(Self::Vec {
                src,
                width: new_width,
                swz: swz.then(outer),
                neg,
                abs,
            }),
            _ => Err("cannot swizzle non-vector VP value".to_string()),
        }
    }

    fn negated(&self) -> Result<Self, String> {
        match *self {
            Self::Vec {
                src,
                width,
                swz,
                neg,
                abs,
            } => Ok(Self::Vec {
                src,
                width,
                swz,
                neg: !neg,
                abs,
            }),
            _ => Err("cannot negate non-vector VP value".to_string()),
        }
    }

    fn absed(&self) -> Result<Self, String> {
        match *self {
            Self::Vec {
                src,
                width,
                swz,
                ..
            } => Ok(Self::Vec {
                src,
                width,
                swz,
                neg: false,
                abs: true,
            }),
            _ => Err("cannot take abs of non-vector VP value".to_string()),
        }
    }
}

struct VpLowerer<'a> {
    module: &'a Module,
    func: &'a Function,
    asm: VpAsm,
    next_temp: u8,
    expr_vals: HashMap<Handle<Expression>, VpVal>,
    locals: HashMap<Handle<LocalVariable>, VpVal>,
    /// Maps each uniform `GlobalVariable` to its base `c[N]` register index.
    uniform_bases: HashMap<Handle<naga::GlobalVariable>, u16>,
    /// Tracks whether each `VpVal::Vec` is an `Input` or `Const` (to avoid NV40 slot conflicts).
    const_zero_reg: Option<u8>,
    const_one_reg: Option<u8>,
}

impl<'a> VpLowerer<'a> {
    fn new(module: &'a Module, func: &'a Function, const_base: u16) -> Result<Self, String> {
        // Assign uniform globals deterministically sorted by (group, binding).
        let mut uniforms: Vec<_> = module
            .global_variables
            .iter()
            .filter(|(_, gv)| gv.space == naga::AddressSpace::Uniform)
            .collect();
        uniforms.sort_by_key(|(_, gv)| {
            gv.binding
                .as_ref()
                .map_or((u32::MAX, u32::MAX), |b| (b.group, b.binding))
        });

        let mut uniform_bases = HashMap::new();
        let mut cursor = const_base;
        for (handle, gv) in uniforms {
            let slots = uniform_vec4_slots(module, gv.ty)?;
            if cursor.checked_add(slots).is_none_or(|end| end > 468) {
                return Err(format!(
                    "VP uniform constant allocation exceeded RSX c[467] limit (base={const_base})"
                ));
            }
            uniform_bases.insert(handle, cursor);
            cursor += slots;
        }

        Ok(Self {
            module,
            func,
            asm: VpAsm::new(),
            next_temp: 0,
            expr_vals: HashMap::new(),
            locals: HashMap::new(),
            uniform_bases,
            const_zero_reg: None,
            const_one_reg: None,
        })
    }

    fn alloc_temp(&mut self) -> Result<u8, String> {
        if self.next_temp >= 31 {
            return Err("RSX vertex program exceeded 31 temporary registers".to_string());
        }
        let r = self.next_temp;
        self.next_temp += 1;
        Ok(r)
    }

    fn materialize_temp(&mut self, val: &VpVal) -> Result<VpVal, String> {
        let (src, width) = val.to_src()?;
        let r = self.alloc_temp()?;
        self.asm.mov(VpDst::r(r), WriteMask::first(width), src);
        Ok(VpVal::temp(r, width))
    }

    /// Ensures two VP operands don't both read `v[N]` or both read `c[N]` in one instruction.
    fn resolve_pair(&mut self, a: &VpVal, b: &VpVal) -> Result<(VpSrc, VpSrc), String> {
        let (sa, _) = a.to_src()?;
        let (sb, _) = b.to_src()?;
        let conflict = (is_vp_input(a) && is_vp_input(b)) || (is_vp_const(a) && is_vp_const(b));
        if conflict {
            let b_tmp = self.materialize_temp(b)?;
            let (sb2, _) = b_tmp.to_src()?;
            Ok((sa, sb2))
        } else {
            Ok((sa, sb))
        }
    }

    fn resolve_triple(
        &mut self,
        a: &VpVal,
        b: &VpVal,
        c: &VpVal,
    ) -> Result<(VpSrc, VpSrc, VpSrc), String> {
        let a_in = is_vp_input(a);
        let a_c = is_vp_const(a);
        let b_val = if (a_in && is_vp_input(b)) || (a_c && is_vp_const(b)) {
            self.materialize_temp(b)?
        } else {
            b.clone()
        };
        let b_in = is_vp_input(&b_val);
        let b_c = is_vp_const(&b_val);
        let c_val = if ((a_in || b_in) && is_vp_input(c)) || ((a_c || b_c) && is_vp_const(c)) {
            self.materialize_temp(c)?
        } else {
            c.clone()
        };
        Ok((a.to_src()?.0, b_val.to_src()?.0, c_val.to_src()?.0))
    }

    fn get_zero_reg(&mut self) -> Result<u8, String> {
        if let Some(r) = self.const_zero_reg {
            return Ok(r);
        }
        let r = self.alloc_temp()?;
        self.asm.sfl(VpDst::r(r), WriteMask::XYZW);
        self.const_zero_reg = Some(r);
        Ok(r)
    }

    fn get_one_reg(&mut self) -> Result<u8, String> {
        if let Some(r) = self.const_one_reg {
            return Ok(r);
        }
        let r = self.alloc_temp()?;
        self.asm.str_one(VpDst::r(r), WriteMask::XYZW);
        self.const_one_reg = Some(r);
        Ok(r)
    }

    /// Synthesizes a VP scalar literal without consuming a constant register.
    fn synth_vp_scalar(&mut self, v: f32) -> Result<VpVal, String> {
        if v == 0.0 {
            let r = self.get_zero_reg()?;
            Ok(VpVal::temp(r, 1).with_swz(Swizzle::XXXX, 1)?)
        } else if v == 1.0 {
            let r = self.get_one_reg()?;
            Ok(VpVal::temp(r, 1).with_swz(Swizzle::XXXX, 1)?)
        } else if v == -1.0 {
            let r = self.get_one_reg()?;
            Ok(VpVal::temp(r, 1).with_swz(Swizzle::XXXX, 1)?.negated()?)
        } else if v == 2.0 {
            let one = self.get_one_reg()?;
            let r = self.alloc_temp()?;
            self.asm.add(VpDst::r(r), WriteMask::X, VpSrc::r(one), VpSrc::r(one));
            Ok(VpVal::temp(r, 1).with_swz(Swizzle::XXXX, 1)?)
        } else if v == 0.5 {
            let one = self.get_one_reg()?;
            let two = self.alloc_temp()?;
            self.asm.add(VpDst::r(two), WriteMask::X, VpSrc::r(one), VpSrc::r(one));
            let half = self.alloc_temp()?;
            self.asm.rcp(VpDst::r(half), WriteMask::X, VpSrc::r(two).swz(Swizzle::XXXX));
            Ok(VpVal::temp(half, 1).with_swz(Swizzle::XXXX, 1)?)
        } else {
            Err(format!(
                "RSX vertex programs do not support arbitrary inline float literal `{v}`; pass it via `var<uniform>` (supported inline VP literals: 0.0, 1.0, -1.0, 2.0, 0.5)"
            ))
        }
    }

    fn make_uniform_val(&self, ty: Handle<Type>, base: u16) -> Result<VpVal, String> {
        match &self.module.types[ty].inner {
            TypeInner::Scalar(_) => Ok(VpVal::uniform(base, 1).with_swz(Swizzle::XXXX, 1)?),
            TypeInner::Vector { size, .. } => Ok(VpVal::uniform(base, vec_size_u8(*size))),
            TypeInner::Matrix { columns, rows, .. } => {
                let nc = vec_size_u8(*columns);
                let nr = vec_size_u8(*rows);
                let cols = (0..nc)
                    .map(|c| VpVal::uniform(base + u16::from(c), nr))
                    .collect();
                Ok(VpVal::Mat { cols, rows: nr })
            }
            TypeInner::Struct { members, .. } => {
                let mut fields = Vec::with_capacity(members.len());
                let mut cursor = base;
                for m in members {
                    fields.push(self.make_uniform_val(m.ty, cursor)?);
                    cursor += uniform_vec4_slots(self.module, m.ty)?;
                }
                Ok(VpVal::Struct { fields })
            }
            other => Err(format!("unsupported VP uniform type: {other:?}")),
        }
    }

    fn ensure_local(&mut self, lv: Handle<LocalVariable>) -> Result<(), String> {
        if self.locals.contains_key(&lv) {
            return Ok(());
        }
        let ty = self.func.local_variables[lv].ty;
        let v = match &self.module.types[ty].inner {
            TypeInner::Struct { members, .. } => {
                // Struct fields are written before being read (e.g. `var out: VsOut;`);
                // avoid emitting a dead `SFL r0` instruction just to initialize placeholders.
                let fields = members
                    .iter()
                    .map(|m| {
                        let w = type_vec_width(self.module, m.ty).unwrap_or(4);
                        VpVal::Vec {
                            src: VpSrc::NONE,
                            width: w,
                            swz: Swizzle::XYZW,
                            neg: false,
                            abs: false,
                        }
                    })
                    .collect();
                VpVal::Struct { fields }
            }
            _ => {
                let w = type_vec_width(self.module, ty)?;
                let r = self.alloc_temp()?;
                self.asm.sfl(VpDst::r(r), WriteMask::first(w));
                VpVal::temp(r, w)
            }
        };
        self.locals.insert(lv, v);
        Ok(())
    }

    fn lower_block(&mut self, block: &naga::Block) -> Result<(), String> {
        for stmt in block {
            match stmt {
                Statement::Emit(range) => {
                    for h in range.clone() {
                        let val = self.eval_expr(h)?;
                        self.expr_vals.insert(h, val);
                    }
                }
                Statement::Block(inner) => self.lower_block(inner)?,
                Statement::Store { pointer, value } => {
                    let val = self.get_expr(*value)?;
                    match &self.func.expressions[*pointer] {
                        Expression::LocalVariable(lv) => {
                            let stored = self.materialize_temp(&val)?;
                            self.locals.insert(*lv, stored);
                        }
                        Expression::AccessIndex { base, index } => {
                            if let Expression::LocalVariable(lv) = &self.func.expressions[*base] {
                                let lv = *lv;
                                self.ensure_local(lv)?;
                                if let Some(VpVal::Struct { fields }) = self.locals.get_mut(&lv) {
                                    if let Some(slot) = fields.get_mut(*index as usize) {
                                        *slot = val;
                                        continue;
                                    }
                                }
                            }
                            return Err("unsupported VP store target".to_string());
                        }
                        _ => return Err("unsupported VP store pointer".to_string()),
                    }
                }
                Statement::Return { value } => {
                    if let Some(ret_expr) = value {
                        let ret_val = self.get_expr(*ret_expr)?;
                        self.emit_return(&ret_val)?;
                    }
                }
                other => {
                    return Err(format!("unsupported VP statement: {other:?}"));
                }
            }
        }
        Ok(())
    }

    fn emit_return(&mut self, ret_val: &VpVal) -> Result<(), String> {
        let Some(result) = &self.func.result else {
            return Ok(());
        };
        if let Some(binding) = &result.binding {
            self.emit_vp_output(binding, ret_val)?;
        } else if let TypeInner::Struct { members, .. } = &self.module.types[result.ty].inner {
            let VpVal::Struct { fields, .. } = ret_val else {
                return Err("expected struct value for VP return".to_string());
            };
            for (member, field_val) in members.iter().zip(fields.iter()) {
                if let Some(binding) = &member.binding {
                    self.emit_vp_output(binding, field_val)?;
                }
            }
        }
        Ok(())
    }

    fn emit_vp_output(&mut self, binding: &Binding, val: &VpVal) -> Result<(), String> {
        let dst = match binding {
            Binding::BuiltIn(BuiltIn::Position { .. }) => VpDst::HPOS,
            Binding::Location { location, .. } => {
                if *location >= 8 {
                    return Err(format!(
                        "VP output @location({location}) exceeds RSX TEX0..TEX7 range (0..=7)"
                    ));
                }
                VpDst::o(7 + *location as u8)
            }
            other => return Err(format!("unsupported VP output binding: {other:?}")),
        };
        let (src, width) = val.to_src()?;
        self.asm.mov(dst, WriteMask::first(width), src);
        Ok(())
    }

    fn get_expr(&mut self, h: Handle<Expression>) -> Result<VpVal, String> {
        if let Some(v) = self.expr_vals.get(&h) {
            return Ok(v.clone());
        }
        let v = self.eval_expr(h)?;
        self.expr_vals.insert(h, v.clone());
        Ok(v)
    }

    fn eval_expr(&mut self, h: Handle<Expression>) -> Result<VpVal, String> {
        match &self.func.expressions[h] {
            Expression::FunctionArgument(idx) => {
                let arg = &self.func.arguments[*idx as usize];
                if let Some(Binding::Location { location, .. }) = &arg.binding {
                    if *location >= 16 {
                        return Err(format!("VP input @location({location}) exceeds v0..v15"));
                    }
                    let w = type_vec_width(self.module, arg.ty)?;
                    Ok(VpVal::input(*location as u8, w))
                } else if let TypeInner::Struct { members, .. } = &self.module.types[arg.ty].inner {
                    let mut fields = Vec::with_capacity(members.len());
                    for m in members {
                        let Some(Binding::Location { location, .. }) = &m.binding else {
                            return Err("VP input struct member missing @location".to_string());
                        };
                        if *location >= 16 {
                            return Err(format!("VP input @location({location}) exceeds v0..v15"));
                        }
                        let w = type_vec_width(self.module, m.ty)?;
                        fields.push(VpVal::input(*location as u8, w));
                    }
                    Ok(VpVal::Struct { fields })
                } else {
                    Err(format!("unsupported VP function argument: {arg:?}"))
                }
            }
            Expression::GlobalVariable(gv) => {
                let Some(&base) = self.uniform_bases.get(gv) else {
                    return Err("unsupported non-uniform global in VP".to_string());
                };
                let ty = self.module.global_variables[*gv].ty;
                self.make_uniform_val(ty, base)
            }
            Expression::LocalVariable(lv) => {
                let lv = *lv;
                self.ensure_local(lv)?;
                Ok(self.locals[&lv].clone())
            }
            Expression::Load { pointer } => match &self.func.expressions[*pointer] {
                Expression::LocalVariable(lv) => {
                    let lv = *lv;
                    self.ensure_local(lv)?;
                    Ok(self.locals[&lv].clone())
                }
                Expression::AccessIndex { base, index } => {
                    if let Expression::LocalVariable(lv) = &self.func.expressions[*base] {
                        let lv = *lv;
                        self.ensure_local(lv)?;
                        if let VpVal::Struct { fields } = &self.locals[&lv] {
                            return fields
                                .get(*index as usize)
                                .cloned()
                                .ok_or_else(|| "VP local struct field out of bounds".to_string());
                        }
                    }
                    self.get_expr(*pointer)
                }
                _ => self.get_expr(*pointer),
            },
            Expression::Literal(lit) => {
                let v = literal_to_f32(*lit)?;
                self.synth_vp_scalar(v)
            }
            Expression::Constant(c) => {
                let init = self.module.constants[*c].init;
                let (vals, w) = eval_const_vec4(self.module, &self.module.global_expressions, init)
                    .ok_or_else(|| "unsupported VP constant expression".to_string())?;
                self.synth_vp_const_vec(vals, w)
            }
            Expression::ZeroValue(ty) => {
                let w = type_vec_width(self.module, *ty)?;
                let z = self.get_zero_reg()?;
                Ok(VpVal::temp(z, w))
            }
            Expression::Splat { size, value } => {
                let v = self.get_expr(*value)?;
                v.with_swz(Swizzle::XXXX, vec_size_u8(*size))
            }
            Expression::Swizzle {
                size,
                vector,
                pattern,
            } => {
                let v = self.get_expr(*vector)?;
                let w = vec_size_u8(*size);
                let mut comps = [0u8; 4];
                for i in 0..usize::from(w) {
                    comps[i] = swz_comp_u8(pattern[i]);
                }
                for i in usize::from(w)..4 {
                    comps[i] = comps[usize::from(w) - 1];
                }
                v.with_swz(Swizzle::new(comps[0], comps[1], comps[2], comps[3]), w)
            }
            Expression::AccessIndex { base, index } => {
                let base_val = self.get_expr(*base)?;
                match base_val {
                    VpVal::Struct { fields, .. } => fields
                        .get(*index as usize)
                        .cloned()
                        .ok_or_else(|| "struct field index out of bounds".to_string()),
                    VpVal::Mat { cols, .. } => cols
                        .get(*index as usize)
                        .cloned()
                        .ok_or_else(|| "matrix column index out of bounds".to_string()),
                    VpVal::Vec { .. } => {
                        let c = *index as u8;
                        base_val.with_swz(Swizzle::splat(c), 1)
                    }
                }
            }
            Expression::Compose { ty, components } => match &self.module.types[*ty].inner {
                TypeInner::Struct { .. } => {
                    let mut fields = Vec::with_capacity(components.len());
                    for &c in components {
                        fields.push(self.get_expr(c)?);
                    }
                    Ok(VpVal::Struct { fields })
                }
                TypeInner::Vector { size, .. } => {
                    let total = vec_size_u8(*size);
                    let dst = self.alloc_temp()?;
                    let mut lane = 0u8;
                    for &c in components {
                        let cv = self.get_expr(c)?;
                        let (src, cw) = cv.to_src()?;
                        for i in 0..cw {
                            let shift = Swizzle::splat(i);
                            let shifted = cv.with_swz(shift, 1)?.to_src()?.0;
                            let _ = src;
                            self.asm.mov(VpDst::r(dst), WriteMask::channel(lane), shifted);
                            lane += 1;
                        }
                    }
                    Ok(VpVal::temp(dst, total))
                }
                TypeInner::Matrix { rows, .. } => {
                    let mut cols = Vec::with_capacity(components.len());
                    for &c in components {
                        cols.push(self.get_expr(c)?);
                    }
                    Ok(VpVal::Mat {
                        cols,
                        rows: vec_size_u8(*rows),
                    })
                }
                other => Err(format!("unsupported VP Compose type: {other:?}")),
            },
            Expression::Unary { op, expr } => {
                let v = self.get_expr(*expr)?;
                match op {
                    UnaryOperator::Negate => v.negated(),
                    other => Err(format!("unsupported VP unary op: {other:?}")),
                }
            }
            Expression::Binary { op, left, right } => self.eval_binary(*op, *left, *right),
            Expression::Math {
                fun,
                arg,
                arg1,
                arg2,
                arg3: _,
            } => self.eval_math(*fun, *arg, *arg1, *arg2),
            Expression::Select {
                condition,
                accept,
                reject,
            } => {
                // select(reject, accept, cond): res = cond * (accept - reject) + reject
                let cond = self.get_expr(*condition)?;
                let acc = self.get_expr(*accept)?;
                let rej = self.get_expr(*reject)?;
                let w = acc.width().unwrap_or(4);
                let mask = WriteMask::first(w);
                let diff = self.alloc_temp()?;
                let neg_rej = rej.negated()?;
                let (sa, sr) = self.resolve_pair(&acc, &neg_rej)?;
                self.asm.add(VpDst::r(diff), mask, sa, sr);
                let dst = self.alloc_temp()?;
                let cond_w = if cond.width() == Some(1) && w > 1 {
                    cond.with_swz(Swizzle::XXXX, w)?
                } else {
                    cond
                };
                let (sc, sd, srej) = self.resolve_triple(&cond_w, &VpVal::temp(diff, w), &rej)?;
                self.asm.mad(VpDst::r(dst), mask, sc, sd, srej);
                Ok(VpVal::temp(dst, w))
            }
            Expression::As { expr, kind, .. } => match kind {
                ScalarKind::Float => self.get_expr(*expr),
                other => Err(format!("unsupported VP cast to {other:?}")),
            },
            other => Err(format!("unsupported VP expression: {other:?}")),
        }
    }

    fn synth_vp_const_vec(&mut self, vals: [f32; 4], width: u8) -> Result<VpVal, String> {
        // Fast-path uniform vectors like (0,0,0,0) or (1,1,1,1)
        if vals[..usize::from(width)].iter().all(|&x| x == vals[0]) {
            let s = self.synth_vp_scalar(vals[0])?;
            return s.with_swz(Swizzle::XXXX, width);
        }
        let dst = self.alloc_temp()?;
        for i in 0..width {
            let s = self.synth_vp_scalar(vals[usize::from(i)])?;
            let (src, _) = s.to_src()?;
            self.asm.mov(VpDst::r(dst), WriteMask::channel(i), src);
        }
        Ok(VpVal::temp(dst, width))
    }

    fn eval_binary(
        &mut self,
        op: BinaryOperator,
        left: Handle<Expression>,
        right: Handle<Expression>,
    ) -> Result<VpVal, String> {
        let lv = self.get_expr(left)?;
        let rv = self.get_expr(right)?;

        // Matrix * Vector (column-major WGSL: sum_i col_i * v[i])
        if let (BinaryOperator::Multiply, VpVal::Mat { cols, rows }, VpVal::Vec { .. }) =
            (op, &lv, &rv)
        {
            let mask = WriteMask::first(*rows);
            let acc = self.alloc_temp()?;
            for (i, col) in cols.iter().enumerate() {
                let vi = rv.with_swz(Swizzle::splat(i as u8), *rows)?;
                let (sc, sv) = self.resolve_pair(col, &vi)?;
                if i == 0 {
                    self.asm.mul(VpDst::r(acc), mask, sc, sv);
                } else {
                    self.asm.mad(VpDst::r(acc), mask, sc, sv, VpSrc::r(acc));
                }
            }
            return Ok(VpVal::temp(acc, *rows));
        }

        // Vector * Matrix (row vector on left: out[i] = dot(v, col_i))
        if let (BinaryOperator::Multiply, VpVal::Vec { width, .. }, VpVal::Mat { cols, .. }) =
            (op, &lv, &rv)
        {
            let out_w = cols.len() as u8;
            let dst = self.alloc_temp()?;
            for (i, col) in cols.iter().enumerate() {
                let (sv, sc) = self.resolve_pair(&lv, col)?;
                match *width {
                    3 => {
                        self.asm.dp3(VpDst::r(dst), WriteMask::channel(i as u8), sv, sc);
                    }
                    4 => {
                        self.asm.dp4(VpDst::r(dst), WriteMask::channel(i as u8), sv, sc);
                    }
                    _ => return Err("unsupported vector*matrix dimension".to_string()),
                }
            }
            return Ok(VpVal::temp(dst, out_w));
        }

        // Broadcast scalar to match vector width
        let lw = lv.width().ok_or("expected vector/scalar on LHS of VP binary op")?;
        let rw = rv.width().ok_or("expected vector/scalar on RHS of VP binary op")?;
        let out_w = lw.max(rw);
        let lv = if lw == 1 && out_w > 1 {
            lv.with_swz(Swizzle::XXXX, out_w)?
        } else {
            lv
        };
        let rv = if rw == 1 && out_w > 1 {
            rv.with_swz(Swizzle::XXXX, out_w)?
        } else {
            rv
        };
        let mask = WriteMask::first(out_w);
        let dst = self.alloc_temp()?;

        match op {
            BinaryOperator::Add => {
                let (sa, sb) = self.resolve_pair(&lv, &rv)?;
                self.asm.add(VpDst::r(dst), mask, sa, sb);
            }
            BinaryOperator::Subtract => {
                let neg_r = rv.negated()?;
                let (sa, sb) = self.resolve_pair(&lv, &neg_r)?;
                self.asm.add(VpDst::r(dst), mask, sa, sb);
            }
            BinaryOperator::Multiply => {
                let (sa, sb) = self.resolve_pair(&lv, &rv)?;
                self.asm.mul(VpDst::r(dst), mask, sa, sb);
            }
            BinaryOperator::Divide => {
                let inv = self.alloc_temp()?;
                for i in 0..out_w {
                    let comp = rv.with_swz(Swizzle::splat(i), 1)?.to_src()?.0;
                    self.asm.rcp(VpDst::r(inv), WriteMask::channel(i), comp);
                }
                let (sa, _) = lv.to_src()?;
                self.asm.mul(VpDst::r(dst), mask, sa, VpSrc::r(inv));
            }
            BinaryOperator::Less => {
                let (sa, sb) = self.resolve_pair(&lv, &rv)?;
                self.asm.slt(VpDst::r(dst), mask, sa, sb);
            }
            BinaryOperator::LessEqual => {
                let (sa, sb) = self.resolve_pair(&lv, &rv)?;
                self.asm.sle(VpDst::r(dst), mask, sa, sb);
            }
            BinaryOperator::Greater => {
                let (sa, sb) = self.resolve_pair(&lv, &rv)?;
                self.asm.sgt(VpDst::r(dst), mask, sa, sb);
            }
            BinaryOperator::GreaterEqual => {
                let (sa, sb) = self.resolve_pair(&lv, &rv)?;
                self.asm.sge(VpDst::r(dst), mask, sa, sb);
            }
            BinaryOperator::Equal => {
                let (sa, sb) = self.resolve_pair(&lv, &rv)?;
                self.asm.seq(VpDst::r(dst), mask, sa, sb);
            }
            BinaryOperator::NotEqual => {
                let (sa, sb) = self.resolve_pair(&lv, &rv)?;
                self.asm.sne(VpDst::r(dst), mask, sa, sb);
            }
            other => return Err(format!("unsupported VP binary operator: {other:?}")),
        }
        Ok(VpVal::temp(dst, out_w))
    }

    fn eval_math(
        &mut self,
        fun: MathFunction,
        arg: Handle<Expression>,
        arg1: Option<Handle<Expression>>,
        arg2: Option<Handle<Expression>>,
    ) -> Result<VpVal, String> {
        let a = self.get_expr(arg)?;
        let w = a.width().ok_or("expected scalar/vector argument to VP math fn")?;
        let mask = WriteMask::first(w);

        match fun {
            MathFunction::Abs => a.absed(),
            MathFunction::Floor => {
                let dst = self.alloc_temp()?;
                let (sa, _) = a.to_src()?;
                self.asm.flr(VpDst::r(dst), mask, sa);
                Ok(VpVal::temp(dst, w))
            }
            MathFunction::Fract => {
                let dst = self.alloc_temp()?;
                let (sa, _) = a.to_src()?;
                self.asm.frc(VpDst::r(dst), mask, sa);
                Ok(VpVal::temp(dst, w))
            }
            MathFunction::Min => {
                let b = self.get_expr(arg1.ok_or("min missing arg1")?)?;
                let dst = self.alloc_temp()?;
                let (sa, sb) = self.resolve_pair(&a, &b)?;
                self.asm.min(VpDst::r(dst), mask, sa, sb);
                Ok(VpVal::temp(dst, w))
            }
            MathFunction::Max => {
                let b = self.get_expr(arg1.ok_or("max missing arg1")?)?;
                let dst = self.alloc_temp()?;
                let (sa, sb) = self.resolve_pair(&a, &b)?;
                self.asm.max(VpDst::r(dst), mask, sa, sb);
                Ok(VpVal::temp(dst, w))
            }
            MathFunction::Clamp => {
                let lo = self.get_expr(arg1.ok_or("clamp missing min")?)?;
                let hi = self.get_expr(arg2.ok_or("clamp missing max")?)?;
                let t = self.alloc_temp()?;
                let (sa, slo) = self.resolve_pair(&a, &lo)?;
                self.asm.max(VpDst::r(t), mask, sa, slo);
                let dst = self.alloc_temp()?;
                let (shi, _) = hi.to_src()?;
                self.asm.min(VpDst::r(dst), mask, VpSrc::r(t), shi);
                Ok(VpVal::temp(dst, w))
            }
            MathFunction::Saturate => {
                let zero = self.get_zero_reg()?;
                let one = self.get_one_reg()?;
                let t = self.alloc_temp()?;
                let (sa, _) = a.to_src()?;
                self.asm.max(VpDst::r(t), mask, sa, VpSrc::r(zero));
                let dst = self.alloc_temp()?;
                self.asm.min(VpDst::r(dst), mask, VpSrc::r(t), VpSrc::r(one));
                Ok(VpVal::temp(dst, w))
            }
            MathFunction::Fma => {
                let b = self.get_expr(arg1.ok_or("fma missing arg1")?)?;
                let c = self.get_expr(arg2.ok_or("fma missing arg2")?)?;
                let dst = self.alloc_temp()?;
                let (sa, sb, sc) = self.resolve_triple(&a, &b, &c)?;
                self.asm.mad(VpDst::r(dst), mask, sa, sb, sc);
                Ok(VpVal::temp(dst, w))
            }
            MathFunction::Mix => {
                let b = self.get_expr(arg1.ok_or("mix missing arg1")?)?;
                let t = self.get_expr(arg2.ok_or("mix missing arg2")?)?;
                let t = if t.width() == Some(1) && w > 1 {
                    t.with_swz(Swizzle::XXXX, w)?
                } else {
                    t
                };
                let diff = self.alloc_temp()?;
                let neg_a = a.negated()?;
                let (sb, sna) = self.resolve_pair(&b, &neg_a)?;
                self.asm.add(VpDst::r(diff), mask, sb, sna);
                let dst = self.alloc_temp()?;
                let (st, sd, sa) = self.resolve_triple(&t, &VpVal::temp(diff, w), &a)?;
                self.asm.mad(VpDst::r(dst), mask, st, sd, sa);
                Ok(VpVal::temp(dst, w))
            }
            MathFunction::Dot => {
                let b = self.get_expr(arg1.ok_or("dot missing arg1")?)?;
                let dst = self.alloc_temp()?;
                let (sa, sb) = self.resolve_pair(&a, &b)?;
                match w {
                    2 => {
                        let prod = self.alloc_temp()?;
                        self.asm.mul(VpDst::r(prod), WriteMask::XY, sa, sb);
                        self.asm.add(
                            VpDst::r(dst),
                            WriteMask::X,
                            VpSrc::r(prod).swz(Swizzle::XXXX),
                            VpSrc::r(prod).swz(Swizzle::YYYY),
                        );
                    }
                    3 => {
                        self.asm.dp3(VpDst::r(dst), WriteMask::X, sa, sb);
                    }
                    4 => {
                        self.asm.dp4(VpDst::r(dst), WriteMask::X, sa, sb);
                    }
                    _ => return Err("dot requires vec2/vec3/vec4".to_string()),
                }
                Ok(VpVal::temp(dst, 1).with_swz(Swizzle::XXXX, 1)?)
            }
            MathFunction::Normalize => {
                let dot = self.alloc_temp()?;
                let a_tmp = self.materialize_temp(&a)?;
                let sa = a_tmp.to_src()?.0;
                match w {
                    3 => {
                        self.asm.dp3(VpDst::r(dot), WriteMask::X, sa, sa);
                    }
                    4 => {
                        self.asm.dp4(VpDst::r(dot), WriteMask::X, sa, sa);
                    }
                    2 => {
                        let prod = self.alloc_temp()?;
                        self.asm.mul(VpDst::r(prod), WriteMask::XY, sa, sa);
                        self.asm.add(
                            VpDst::r(dot),
                            WriteMask::X,
                            VpSrc::r(prod).swz(Swizzle::XXXX),
                            VpSrc::r(prod).swz(Swizzle::YYYY),
                        );
                    }
                    _ => return Err("normalize requires vector".to_string()),
                }
                let rsq = self.alloc_temp()?;
                self.asm.rsq(VpDst::r(rsq), WriteMask::X, VpSrc::r(dot).swz(Swizzle::XXXX));
                let dst = self.alloc_temp()?;
                self.asm.mul(VpDst::r(dst), mask, sa, VpSrc::r(rsq).swz(Swizzle::XXXX));
                Ok(VpVal::temp(dst, w))
            }
            MathFunction::Length => {
                let a_tmp = self.materialize_temp(&a)?;
                let sa = a_tmp.to_src()?.0;
                let dot = self.alloc_temp()?;
                match w {
                    3 => {
                        self.asm.dp3(VpDst::r(dot), WriteMask::X, sa, sa);
                    }
                    4 => {
                        self.asm.dp4(VpDst::r(dot), WriteMask::X, sa, sa);
                    }
                    2 => {
                        let prod = self.alloc_temp()?;
                        self.asm.mul(VpDst::r(prod), WriteMask::XY, sa, sa);
                        self.asm.add(
                            VpDst::r(dot),
                            WriteMask::X,
                            VpSrc::r(prod).swz(Swizzle::XXXX),
                            VpSrc::r(prod).swz(Swizzle::YYYY),
                        );
                    }
                    _ => {
                        let dst = self.alloc_temp()?;
                        self.asm.mov(VpDst::r(dst), WriteMask::X, sa.abs());
                        return VpVal::temp(dst, 1).with_swz(Swizzle::XXXX, 1);
                    }
                }
                let rsq = self.alloc_temp()?;
                self.asm.rsq(VpDst::r(rsq), WriteMask::X, VpSrc::r(dot).swz(Swizzle::XXXX));
                let dst = self.alloc_temp()?;
                self.asm.rcp(VpDst::r(dst), WriteMask::X, VpSrc::r(rsq).swz(Swizzle::XXXX));
                Ok(VpVal::temp(dst, 1).with_swz(Swizzle::XXXX, 1)?)
            }
            MathFunction::Cross => {
                let b = self.get_expr(arg1.ok_or("cross missing arg1")?)?;
                let a_tmp = self.materialize_temp(&a)?;
                let b_tmp = self.materialize_temp(&b)?;
                let sa = a_tmp.to_src()?.0;
                let sb = b_tmp.to_src()?.0;
                let yzx = Swizzle::new(1, 2, 0, 3);
                let zxy = Swizzle::new(2, 0, 1, 3);
                let prod = self.alloc_temp()?;
                self.asm.mul(VpDst::r(prod), WriteMask::XYZ, sa.swz(yzx), sb.swz(zxy));
                let dst = self.alloc_temp()?;
                self.asm.mad(
                    VpDst::r(dst),
                    WriteMask::XYZ,
                    sa.swz(zxy).neg(),
                    sb.swz(yzx),
                    VpSrc::r(prod),
                );
                Ok(VpVal::temp(dst, 3))
            }
            MathFunction::Sin
            | MathFunction::Cos
            | MathFunction::Exp2
            | MathFunction::Log2
            | MathFunction::InverseSqrt
            | MathFunction::Sqrt => {
                let dst = self.alloc_temp()?;
                for i in 0..w {
                    let comp = a.with_swz(Swizzle::splat(i), 1)?.to_src()?.0;
                    let ch = WriteMask::channel(i);
                    match fun {
                        MathFunction::Sin => {
                            self.asm.sin(VpDst::r(dst), ch, comp);
                        }
                        MathFunction::Cos => {
                            self.asm.cos(VpDst::r(dst), ch, comp);
                        }
                        MathFunction::Exp2 => {
                            self.asm.ex2(VpDst::r(dst), ch, comp);
                        }
                        MathFunction::Log2 => {
                            self.asm.lg2(VpDst::r(dst), ch, comp);
                        }
                        MathFunction::InverseSqrt => {
                            self.asm.rsq(VpDst::r(dst), ch, comp);
                        }
                        MathFunction::Sqrt => {
                            let rsq = self.alloc_temp()?;
                            self.asm.rsq(VpDst::r(rsq), WriteMask::X, comp);
                            self.asm.rcp(VpDst::r(dst), ch, VpSrc::r(rsq).swz(Swizzle::XXXX));
                        }
                        _ => unreachable!(),
                    }
                }
                Ok(VpVal::temp(dst, w))
            }
            MathFunction::Pow => {
                let b = self.get_expr(arg1.ok_or("pow missing arg1")?)?;
                let dst = self.alloc_temp()?;
                for i in 0..w {
                    let ca = a.with_swz(Swizzle::splat(i), 1)?.to_src()?.0;
                    let cb = b.with_swz(Swizzle::splat(i), 1)?.to_src()?.0;
                    let lg = self.alloc_temp()?;
                    self.asm.lg2(VpDst::r(lg), WriteMask::X, ca);
                    let prod = self.alloc_temp()?;
                    self.asm.mul(VpDst::r(prod), WriteMask::X, VpSrc::r(lg), cb);
                    self.asm.ex2(VpDst::r(dst), WriteMask::channel(i), VpSrc::r(prod).swz(Swizzle::XXXX));
                }
                Ok(VpVal::temp(dst, w))
            }
            MathFunction::Step => {
                // step(edge, x) = x >= edge ? 1.0 : 0.0
                let x = self.get_expr(arg1.ok_or("step missing arg1")?)?;
                let dst = self.alloc_temp()?;
                let (sx, se) = self.resolve_pair(&x, &a)?;
                self.asm.sge(VpDst::r(dst), mask, sx, se);
                Ok(VpVal::temp(dst, w))
            }
            other => Err(format!("unsupported VP math function: {other:?}")),
        }
    }
}

fn is_vp_input(v: &VpVal) -> bool {
    matches!(v, VpVal::Vec { src, .. } if format!("{src:?}").contains("Input"))
}

fn is_vp_const(v: &VpVal) -> bool {
    matches!(v, VpVal::Vec { src, .. } if format!("{src:?}").contains("Const"))
}

pub fn compile_wgsl_vp(
    source: &str,
    entry: Option<&str>,
    const_base: u16,
) -> Result<VpOutput, String> {
    let module = parse_and_validate(source)?;
    let func = find_entry_point(&module, ShaderStage::Vertex, entry)?;
    let mut lowerer = VpLowerer::new(&module, func, const_base)?;
    lowerer.lower_block(&func.body)?;
    if lowerer.asm.instruction_count() == 0 {
        // Ensure non-empty vertex program
        lowerer.asm.emit_vec(
            VpVecOp::Nop,
            VpDst::None,
            WriteMask::NONE,
            VpSrc::NONE,
            VpSrc::NONE,
            VpSrc::NONE,
        );
    }
    let instruction_count = lowerer.asm.instruction_count();
    let attribute_input_mask = lowerer.asm.attribute_input_mask();
    let attribute_output_mask = lowerer.asm.attribute_output_mask();
    let registers = lowerer.asm.registers();
    let words = lowerer.asm.finish();
    Ok(VpOutput {
        words,
        instruction_count,
        attribute_input_mask,
        attribute_output_mask,
        registers,
    })
}

// ===========================================================================
// Fragment Program (FP) Lowering
// ===========================================================================

#[derive(Clone, Debug)]
enum FpVal {
    Vec {
        src: FpSrc,
        width: u8,
        swz: Swizzle,
        neg: bool,
        abs: bool,
        kind: FpSrcTag,
        temp_reg: Option<u8>,
    },
    TextureUnit(u8),
    Struct {
        fields: Vec<Self>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FpSrcTag {
    Temp,
    Input,
    Const,
}

impl FpVal {
    const fn temp(reg: u8, width: u8) -> Self {
        Self::Vec {
            src: FpSrc::r(reg),
            width,
            swz: Swizzle::XYZW,
            neg: false,
            abs: false,
            kind: FpSrcTag::Temp,
            temp_reg: Some(reg),
        }
    }

    const fn input_tc(unit: u8, width: u8) -> Self {
        Self::Vec {
            src: FpSrc::texcoord(unit),
            width,
            swz: Swizzle::XYZW,
            neg: false,
            abs: false,
            kind: FpSrcTag::Input,
            temp_reg: None,
        }
    }

    const fn const4(vals: [f32; 4], width: u8) -> Self {
        Self::Vec {
            src: FpSrc::const4(vals),
            width,
            swz: Swizzle::XYZW,
            neg: false,
            abs: false,
            kind: FpSrcTag::Const,
            temp_reg: None,
        }
    }

    const fn temp_reg(&self) -> Option<u8> {
        match *self {
            Self::Vec { temp_reg, .. } => temp_reg,
            _ => None,
        }
    }

    fn to_src(&self) -> Result<(FpSrc, u8), String> {
        match *self {
            Self::Vec {
                src,
                width,
                swz,
                neg,
                abs,
                ..
            } => {
                let mut s = src.swz(swz);
                if neg {
                    s = s.neg();
                }
                if abs {
                    s = s.abs();
                }
                Ok((s, width))
            }
            _ => Err("expected scalar or vector value in FP expression".to_string()),
        }
    }

    const fn width(&self) -> Option<u8> {
        match self {
            Self::Vec { width, .. } => Some(*width),
            _ => None,
        }
    }

    const fn tag(&self) -> Option<FpSrcTag> {
        match self {
            Self::Vec { kind, .. } => Some(*kind),
            _ => None,
        }
    }

    fn with_swz(&self, outer: Swizzle, new_width: u8) -> Result<Self, String> {
        match *self {
            Self::Vec {
                src,
                swz,
                neg,
                abs,
                kind,
                temp_reg,
                ..
            } => Ok(Self::Vec {
                src,
                width: new_width,
                swz: swz.then(outer),
                neg,
                abs,
                kind,
                temp_reg,
            }),
            _ => Err("cannot swizzle non-vector FP value".to_string()),
        }
    }

    fn negated(&self) -> Result<Self, String> {
        match *self {
            Self::Vec {
                src,
                width,
                swz,
                neg,
                abs,
                kind,
                temp_reg,
            } => Ok(Self::Vec {
                src,
                width,
                swz,
                neg: !neg,
                abs,
                kind,
                temp_reg,
            }),
            _ => Err("cannot negate non-vector FP value".to_string()),
        }
    }

    fn absed(&self) -> Result<Self, String> {
        match *self {
            Self::Vec {
                src,
                width,
                swz,
                kind,
                temp_reg,
                ..
            } => Ok(Self::Vec {
                src,
                width,
                swz,
                neg: false,
                abs: true,
                kind,
                temp_reg,
            }),
            _ => Err("cannot take abs of non-vector FP value".to_string()),
        }
    }
}

struct RegPool {
    next: u8,
    limit: u8,
    free: Vec<u8>,
    refs: [u32; 48],
}

impl RegPool {
    const fn new(first: u8, limit: u8) -> Self {
        Self {
            next: first,
            limit,
            free: Vec::new(),
            refs: [0; 48],
        }
    }

    fn alloc(&mut self) -> Result<u8, String> {
        if let Some(pos) = self
            .free
            .iter()
            .enumerate()
            .min_by_key(|(_, &r)| r)
            .map(|(i, _)| i)
        {
            return Ok(self.free.swap_remove(pos));
        }
        if self.next >= self.limit {
            return Err(format!(
                "RSX shader exceeded {} temporary registers",
                self.limit
            ));
        }
        let r = self.next;
        self.next += 1;
        Ok(r)
    }

    fn retain(&mut self, r: u8) {
        self.refs[usize::from(r)] += 1;
    }

    fn release(&mut self, r: u8) {
        let slot = &mut self.refs[usize::from(r)];
        if *slot > 0 {
            *slot -= 1;
            if *slot == 0 && !self.free.contains(&r) {
                self.free.push(r);
            }
        }
    }

    fn free_scratch(&mut self, r: u8) {
        if self.refs[usize::from(r)] == 0 && !self.free.contains(&r) {
            self.free.push(r);
        }
    }
}

fn retain_fp_val(pool: &mut RegPool, val: &FpVal) {
    match val {
        FpVal::Vec {
            temp_reg: Some(r), ..
        } => pool.retain(*r),
        FpVal::Struct { fields } => {
            for f in fields {
                retain_fp_val(pool, f);
            }
        }
        _ => {}
    }
}

fn release_fp_val(pool: &mut RegPool, val: &FpVal) {
    match val {
        FpVal::Vec {
            temp_reg: Some(r), ..
        } => pool.release(*r),
        FpVal::Struct { fields } => {
            for f in fields {
                release_fp_val(pool, f);
            }
        }
        _ => {}
    }
}

fn count_block_uses(block: &naga::Block, func: &Function, uses: &mut HashMap<Handle<Expression>, usize>) {
    fn bump(uses: &mut HashMap<Handle<Expression>, usize>, h: Handle<Expression>) {
        *uses.entry(h).or_insert(0) += 1;
    }
    fn count_expr(e: &Expression, uses: &mut HashMap<Handle<Expression>, usize>) {
        match e {
            Expression::Access { base, index } => {
                bump(uses, *base);
                bump(uses, *index);
            }
            Expression::AccessIndex { base, .. }
            | Expression::Splat { value: base, .. }
            | Expression::Swizzle { vector: base, .. }
            | Expression::Load { pointer: base }
            | Expression::Unary { expr: base, .. }
            | Expression::As { expr: base, .. }
            | Expression::Derivative { expr: base, .. } => bump(uses, *base),
            Expression::Compose { components, .. } => {
                for &c in components {
                    bump(uses, c);
                }
            }
            Expression::Binary { left, right, .. } => {
                bump(uses, *left);
                bump(uses, *right);
            }
            Expression::Select {
                condition,
                accept,
                reject,
            } => {
                bump(uses, *condition);
                bump(uses, *accept);
                bump(uses, *reject);
            }
            Expression::Math {
                arg,
                arg1,
                arg2,
                arg3,
                ..
            } => {
                bump(uses, *arg);
                if let Some(a) = arg1 {
                    bump(uses, *a);
                }
                if let Some(a) = arg2 {
                    bump(uses, *a);
                }
                if let Some(a) = arg3 {
                    bump(uses, *a);
                }
            }
            Expression::ImageSample {
                image,
                sampler,
                coordinate,
                ..
            } => {
                bump(uses, *image);
                bump(uses, *sampler);
                bump(uses, *coordinate);
            }
            _ => {}
        }
    }

    for stmt in block {
        match stmt {
            Statement::Emit(range) => {
                for h in range.clone() {
                    count_expr(&func.expressions[h], uses);
                }
            }
            Statement::Block(inner) => count_block_uses(inner, func, uses),
            Statement::Store { pointer, value } => {
                bump(uses, *pointer);
                bump(uses, *value);
            }
            Statement::Return { value: Some(v) } => bump(uses, *v),
            Statement::Call { arguments, .. } => {
                for &a in arguments {
                    bump(uses, a);
                }
            }
            _ => {}
        }
    }
}

type ResolvedFpTriple = (FpSrc, FpSrc, FpSrc, [Option<u8>; 2]);

struct FpLowerer<'a> {
    module: &'a Module,
    func: &'a Function,
    asm: &'a mut FpAsm,
    regs: &'a mut RegPool,
    /// Present when lowering an inlined helper function; `None` for the `@fragment` entry point.
    call_args: Option<Vec<FpVal>>,
    call_return: Option<FpVal>,
    expr_vals: HashMap<Handle<Expression>, FpVal>,
    remaining_uses: HashMap<Handle<Expression>, usize>,
    pending_releases: Vec<FpVal>,
    locals: HashMap<Handle<LocalVariable>, FpVal>,
}

impl<'a> FpLowerer<'a> {
    fn new(
        module: &'a Module,
        func: &'a Function,
        asm: &'a mut FpAsm,
        regs: &'a mut RegPool,
        call_args: Option<Vec<FpVal>>,
    ) -> Self {
        let mut remaining_uses = HashMap::new();
        count_block_uses(&func.body, func, &mut remaining_uses);
        Self {
            module,
            func,
            asm,
            regs,
            call_args,
            call_return: None,
            expr_vals: HashMap::new(),
            remaining_uses,
            pending_releases: Vec::new(),
            locals: HashMap::new(),
        }
    }

    fn flush_releases(&mut self) {
        for v in self.pending_releases.drain(..) {
            release_fp_val(self.regs, &v);
        }
    }

    fn alloc_temp(&mut self) -> Result<u8, String> {
        self.regs.alloc()
    }

    fn store_expr_val(&mut self, h: Handle<Expression>, val: FpVal) {
        if self.remaining_uses.get(&h).copied().unwrap_or(0) > 0 {
            retain_fp_val(self.regs, &val);
            self.expr_vals.insert(h, val);
        } else if let Some(r) = val.temp_reg() {
            self.regs.free_scratch(r);
        }
    }

    fn release_frame(&mut self) {
        self.flush_releases();
        let vals: Vec<_> = self.expr_vals.drain().map(|(_, v)| v).collect();
        for v in vals {
            release_fp_val(self.regs, &v);
        }
        let locs: Vec<_> = self.locals.drain().map(|(_, v)| v).collect();
        for v in locs {
            release_fp_val(self.regs, &v);
        }
    }

    fn materialize_temp(&mut self, val: &FpVal) -> Result<FpVal, String> {
        let (src, width) = val.to_src()?;
        let r = self.alloc_temp()?;
        self.asm.mov(FpReg::r(r), WriteMask::first(width), src);
        Ok(FpVal::temp(r, width))
    }

    /// Ensures two FP operands don't both use `Input` or both use embedded `Const`.
    /// Returns `(src_a, src_b, optional_scratch_reg_to_free)`.
    fn resolve_pair(&mut self, a: &FpVal, b: &FpVal) -> Result<(FpSrc, FpSrc, Option<u8>), String> {
        let conflict = matches!(
            (a.tag(), b.tag()),
            (Some(FpSrcTag::Input), Some(FpSrcTag::Input))
                | (Some(FpSrcTag::Const), Some(FpSrcTag::Const))
        );
        if conflict {
            let b_val = self.materialize_temp(b)?;
            let scratch = b_val.temp_reg();
            Ok((a.to_src()?.0, b_val.to_src()?.0, scratch))
        } else {
            Ok((a.to_src()?.0, b.to_src()?.0, None))
        }
    }

    fn resolve_triple(
        &mut self,
        a: &FpVal,
        b: &FpVal,
        c: &FpVal,
    ) -> Result<ResolvedFpTriple, String> {
        let a_in = a.tag() == Some(FpSrcTag::Input);
        let a_c = a.tag() == Some(FpSrcTag::Const);
        let (b_val, sb_reg) = if (a_in && b.tag() == Some(FpSrcTag::Input))
            || (a_c && b.tag() == Some(FpSrcTag::Const))
        {
            let t = self.materialize_temp(b)?;
            let r = t.temp_reg();
            (t, r)
        } else {
            (b.clone(), None)
        };
        let b_in = b_val.tag() == Some(FpSrcTag::Input);
        let b_c = b_val.tag() == Some(FpSrcTag::Const);
        let (c_val, sc_reg) = if ((a_in || b_in) && c.tag() == Some(FpSrcTag::Input))
            || ((a_c || b_c) && c.tag() == Some(FpSrcTag::Const))
        {
            let t = self.materialize_temp(c)?;
            let r = t.temp_reg();
            (t, r)
        } else {
            (c.clone(), None)
        };
        Ok((
            a.to_src()?.0,
            b_val.to_src()?.0,
            c_val.to_src()?.0,
            [sb_reg, sc_reg],
        ))
    }

    fn lower_block(&mut self, block: &naga::Block) -> Result<(), String> {
        for stmt in block {
            match stmt {
                Statement::Emit(range) => {
                    for h in range.clone() {
                        let val = self.eval_expr(h)?;
                        self.store_expr_val(h, val);
                        self.flush_releases();
                    }
                }
                Statement::Block(inner) => self.lower_block(inner)?,
                Statement::Call {
                    function,
                    arguments,
                    result,
                } => {
                    let mut eval_args = Vec::with_capacity(arguments.len());
                    for &arg_h in arguments {
                        let v = self.get_expr(arg_h)?;
                        retain_fp_val(self.regs, &v);
                        eval_args.push(v);
                    }
                    self.flush_releases();
                    let callee_fn = &self.module.functions[*function];
                    let ret_val = {
                        let mut sub = FpLowerer::new(
                            self.module,
                            callee_fn,
                            self.asm,
                            self.regs,
                            Some(eval_args.clone()),
                        );
                        sub.lower_block(&callee_fn.body)?;
                        let rv = sub.call_return.take();
                        if let Some(ref v) = rv {
                            retain_fp_val(sub.regs, v);
                        }
                        sub.release_frame();
                        rv
                    };
                    for a in eval_args {
                        release_fp_val(self.regs, &a);
                    }
                    if let (Some(res_h), Some(rv)) = (result, ret_val) {
                        self.store_expr_val(*res_h, rv.clone());
                        release_fp_val(self.regs, &rv);
                    }
                }
                Statement::Store { pointer, value } => {
                    let val = self.get_expr(*value)?;
                    if let Expression::LocalVariable(lv) = &self.func.expressions[*pointer] {
                        let stored = self.materialize_temp(&val)?;
                        retain_fp_val(self.regs, &stored);
                        if let Some(old) = self.locals.insert(*lv, stored) {
                            release_fp_val(self.regs, &old);
                        }
                        self.flush_releases();
                    } else {
                        return Err("unsupported FP store pointer".to_string());
                    }
                }
                Statement::Kill => {
                    self.asm.kil();
                }
                Statement::Return { value } => {
                    if let Some(ret_expr) = value {
                        let ret_val = self.get_expr(*ret_expr)?;
                        if self.call_args.is_some() {
                            let mat = self.materialize_temp(&ret_val)?;
                            self.call_return = Some(mat);
                        } else {
                            let (src, width) = ret_val.to_src()?;
                            self.asm.mov(FpReg::r(0), WriteMask::first(width), src);
                        }
                        self.flush_releases();
                    }
                }
                other => return Err(format!("unsupported FP statement: {other:?}")),
            }
        }
        Ok(())
    }

    fn get_expr(&mut self, h: Handle<Expression>) -> Result<FpVal, String> {
        if let Some(v) = self.expr_vals.get(&h).cloned() {
            if let Some(rem) = self.remaining_uses.get_mut(&h) {
                *rem = rem.saturating_sub(1);
                if *rem == 0 {
                    if let Some(dead) = self.expr_vals.remove(&h) {
                        self.pending_releases.push(dead);
                    }
                }
            }
            return Ok(v);
        }
        let v = self.eval_expr(h)?;
        if let Some(rem) = self.remaining_uses.get_mut(&h) {
            *rem = rem.saturating_sub(1);
            if *rem > 0 {
                retain_fp_val(self.regs, &v);
                self.expr_vals.insert(h, v.clone());
            }
        }
        Ok(v)
    }

    fn eval_expr(&mut self, h: Handle<Expression>) -> Result<FpVal, String> {
        match &self.func.expressions[h] {
            Expression::FunctionArgument(idx) => {
                if let Some(args) = &self.call_args {
                    return args
                        .get(*idx as usize)
                        .cloned()
                        .ok_or_else(|| "FP helper argument index out of bounds".to_string());
                }
                let arg = &self.func.arguments[*idx as usize];
                if let Some(binding) = &arg.binding {
                    self.bind_fp_input(binding, arg.ty)
                } else if let TypeInner::Struct { members, .. } = &self.module.types[arg.ty].inner {
                    let mut fields = Vec::with_capacity(members.len());
                    for m in members {
                        let binding = m
                            .binding
                            .as_ref()
                            .ok_or("FP input struct member missing binding")?;
                        fields.push(self.bind_fp_input(binding, m.ty)?);
                    }
                    Ok(FpVal::Struct { fields })
                } else {
                    Err(format!("unsupported FP function argument: {arg:?}"))
                }
            }
            Expression::GlobalVariable(gv) => {
                let var = &self.module.global_variables[*gv];
                match &self.module.types[var.ty].inner {
                    TypeInner::Image {
                        dim: ImageDimension::D2,
                        ..
                    } => {
                        let binding = var
                            .binding
                            .as_ref()
                            .ok_or("texture_2d missing @binding(N)")?;
                        if binding.binding >= 16 {
                            return Err(format!(
                                "texture @binding({}) exceeds RSX 0..15 texture units",
                                binding.binding
                            ));
                        }
                        Ok(FpVal::TextureUnit(binding.binding as u8))
                    }
                    TypeInner::Sampler { .. } => Ok(FpVal::TextureUnit(0)),
                    other => Err(format!(
                        "unsupported FP global variable type `{other:?}` (use inline literals or vertex varyings)"
                    )),
                }
            }
            Expression::LocalVariable(lv) => {
                if let Some(v) = self.locals.get(lv) {
                    return Ok(v.clone());
                }
                let ty = self.func.local_variables[*lv].ty;
                let w = type_vec_width(self.module, ty)?;
                let r = self.alloc_temp()?;
                self.asm
                    .mov(FpReg::r(r), WriteMask::first(w), FpSrc::const4([0.0; 4]));
                let v = FpVal::temp(r, w);
                retain_fp_val(self.regs, &v);
                self.locals.insert(*lv, v.clone());
                Ok(v)
            }
            Expression::Load { pointer } => match &self.func.expressions[*pointer] {
                Expression::LocalVariable(lv) => {
                    if let Some(v) = self.locals.get(lv) {
                        return Ok(v.clone());
                    }
                    self.eval_expr(*pointer)
                }
                _ => self.get_expr(*pointer),
            },
            Expression::Literal(lit) => {
                let v = literal_to_f32(*lit)?;
                Ok(FpVal::const4([v, v, v, v], 1))
            }
            Expression::Constant(c) => {
                let init = self.module.constants[*c].init;
                let (vals, w) = eval_const_vec4(self.module, &self.module.global_expressions, init)
                    .ok_or_else(|| "unsupported FP constant expression".to_string())?;
                Ok(FpVal::const4(vals, w))
            }
            Expression::ZeroValue(ty) => {
                let w = type_vec_width(self.module, *ty)?;
                Ok(FpVal::const4([0.0; 4], w))
            }
            Expression::Splat { size, value } => {
                let v = self.get_expr(*value)?;
                v.with_swz(Swizzle::XXXX, vec_size_u8(*size))
            }
            Expression::Swizzle {
                size,
                vector,
                pattern,
            } => {
                let v = self.get_expr(*vector)?;
                let w = vec_size_u8(*size);
                let mut comps = [0u8; 4];
                for i in 0..usize::from(w) {
                    comps[i] = swz_comp_u8(pattern[i]);
                }
                for i in usize::from(w)..4 {
                    comps[i] = comps[usize::from(w) - 1];
                }
                v.with_swz(Swizzle::new(comps[0], comps[1], comps[2], comps[3]), w)
            }
            Expression::AccessIndex { base, index } => {
                let base_val = self.get_expr(*base)?;
                match base_val {
                    FpVal::Struct { fields } => fields
                        .get(*index as usize)
                        .cloned()
                        .ok_or_else(|| "FP struct field index out of bounds".to_string()),
                    FpVal::Vec { .. } => base_val.with_swz(Swizzle::splat(*index as u8), 1),
                    FpVal::TextureUnit(_) => Err("cannot index texture unit".to_string()),
                }
            }
            Expression::Compose { ty, components } => {
                if let Some((vals, w)) = eval_const_vec4(self.module, &self.func.expressions, h) {
                    return Ok(FpVal::const4(vals, w));
                }
                let TypeInner::Vector { size, .. } = &self.module.types[*ty].inner else {
                    return Err("unsupported FP Compose type".to_string());
                };
                let total = vec_size_u8(*size);
                let dst = self.alloc_temp()?;
                let mut lane = 0u8;
                for &c in components {
                    let cv = self.get_expr(c)?;
                    let cw = cv.width().ok_or("expected vector/scalar in FP Compose")?;
                    for i in 0..cw {
                        let shifted = cv.with_swz(Swizzle::splat(i), 1)?.to_src()?.0;
                        self.asm.mov(FpReg::r(dst), WriteMask::channel(lane), shifted);
                        lane += 1;
                    }
                }
                Ok(FpVal::temp(dst, total))
            }
            Expression::ImageSample {
                image,
                coordinate,
                ..
            } => {
                let FpVal::TextureUnit(unit) = self.get_expr(*image)? else {
                    return Err("textureSample image operand is not a texture_2d".to_string());
                };
                let coord = self.get_expr(*coordinate)?;
                let (sc, _) = coord.to_src()?;
                let dst = self.alloc_temp()?;
                self.asm.tex(FpReg::r(dst), WriteMask::XYZW, sc, unit);
                Ok(FpVal::temp(dst, 4))
            }
            Expression::Unary { op, expr } => {
                let v = self.get_expr(*expr)?;
                match op {
                    UnaryOperator::Negate => v.negated(),
                    other => Err(format!("unsupported FP unary op: {other:?}")),
                }
            }
            Expression::Binary { op, left, right } => self.eval_binary(*op, *left, *right),
            Expression::Math {
                fun,
                arg,
                arg1,
                arg2,
                arg3: _,
            } => self.eval_math(*fun, *arg, *arg1, *arg2),
            Expression::Select {
                condition,
                accept,
                reject,
            } => {
                let cond = self.get_expr(*condition)?;
                let acc = self.get_expr(*accept)?;
                let rej = self.get_expr(*reject)?;
                let w = acc.width().unwrap_or(4);
                let mask = WriteMask::first(w);
                let cond_w = if cond.width() == Some(1) && w > 1 {
                    cond.with_swz(Swizzle::XXXX, w)?
                } else {
                    cond
                };
                let neg_rej = rej.negated()?;
                let diff = self.alloc_temp()?;
                let (sa, sr, s1) = self.resolve_pair(&acc, &neg_rej)?;
                self.asm.add(FpReg::r(diff), mask, sa, sr);
                if let Some(r) = s1 {
                    self.regs.free_scratch(r);
                }
                let dst = self.alloc_temp()?;
                let (sc, sd, srej, [s2, s3]) =
                    self.resolve_triple(&cond_w, &FpVal::temp(diff, w), &rej)?;
                self.asm.mad(FpReg::r(dst), mask, sc, sd, srej);
                self.regs.free_scratch(diff);
                if let Some(r) = s2 {
                    self.regs.free_scratch(r);
                }
                if let Some(r) = s3 {
                    self.regs.free_scratch(r);
                }
                Ok(FpVal::temp(dst, w))
            }
            Expression::Derivative { axis, expr, .. } => {
                let v = self.get_expr(*expr)?;
                let (sv, w) = v.to_src()?;
                let dst = self.alloc_temp()?;
                match axis {
                    naga::DerivativeAxis::X => {
                        self.asm.ddx(FpReg::r(dst), WriteMask::first(w), sv);
                    }
                    naga::DerivativeAxis::Y => {
                        self.asm.ddy(FpReg::r(dst), WriteMask::first(w), sv);
                    }
                    naga::DerivativeAxis::Width => {
                        let dx = self.alloc_temp()?;
                        let dy = self.alloc_temp()?;
                        self.asm.ddx(FpReg::r(dx), WriteMask::first(w), sv);
                        self.asm.ddy(FpReg::r(dy), WriteMask::first(w), sv);
                        self.asm.add(
                            FpReg::r(dst),
                            WriteMask::first(w),
                            FpSrc::r(dx).abs(),
                            FpSrc::r(dy).abs(),
                        );
                        self.regs.free_scratch(dx);
                        self.regs.free_scratch(dy);
                    }
                }
                Ok(FpVal::temp(dst, w))
            }
            Expression::As { expr, kind, .. } => match kind {
                ScalarKind::Float => self.get_expr(*expr),
                other => Err(format!("unsupported FP cast to {other:?}")),
            },
            other => Err(format!("unsupported FP expression: {other:?}")),
        }
    }

    fn bind_fp_input(&self, binding: &Binding, ty: Handle<Type>) -> Result<FpVal, String> {
        let w = type_vec_width(self.module, ty)?;
        match binding {
            Binding::BuiltIn(BuiltIn::Position { .. }) => Ok(FpVal::Vec {
                src: FpSrc::input(0),
                width: w,
                swz: Swizzle::XYZW,
                neg: false,
                abs: false,
                kind: FpSrcTag::Input,
                temp_reg: None,
            }),
            Binding::Location { location, .. } => {
                if *location >= 8 {
                    return Err(format!(
                        "FP input @location({location}) exceeds RSX TEX0..TEX7 range (0..=7)"
                    ));
                }
                Ok(FpVal::input_tc(*location as u8, w))
            }
            other => Err(format!("unsupported FP input binding: {other:?}")),
        }
    }

    fn eval_binary(
        &mut self,
        op: BinaryOperator,
        left: Handle<Expression>,
        right: Handle<Expression>,
    ) -> Result<FpVal, String> {
        let lv = self.get_expr(left)?;
        let rv = self.get_expr(right)?;
        let lw = lv.width().ok_or("expected vector/scalar on LHS of FP binary op")?;
        let rw = rv.width().ok_or("expected vector/scalar on RHS of FP binary op")?;
        let out_w = lw.max(rw);
        let lv = if lw == 1 && out_w > 1 {
            lv.with_swz(Swizzle::XXXX, out_w)?
        } else {
            lv
        };
        let rv = if rw == 1 && out_w > 1 {
            rv.with_swz(Swizzle::XXXX, out_w)?
        } else {
            rv
        };
        let mask = WriteMask::first(out_w);
        let dst = self.alloc_temp()?;

        let mut scratch = None;
        match op {
            BinaryOperator::Add => {
                let (sa, sb, s) = self.resolve_pair(&lv, &rv)?;
                scratch = s;
                self.asm.add(FpReg::r(dst), mask, sa, sb);
            }
            BinaryOperator::Subtract => {
                let neg_r = rv.negated()?;
                let (sa, sb, s) = self.resolve_pair(&lv, &neg_r)?;
                scratch = s;
                self.asm.add(FpReg::r(dst), mask, sa, sb);
            }
            BinaryOperator::Multiply => {
                let (sa, sb, s) = self.resolve_pair(&lv, &rv)?;
                scratch = s;
                self.asm.mul(FpReg::r(dst), mask, sa, sb);
            }
            BinaryOperator::Divide => {
                let inv = self.alloc_temp()?;
                for i in 0..out_w {
                    let comp = rv.with_swz(Swizzle::splat(i), 1)?.to_src()?.0;
                    self.asm.rcp(FpReg::r(inv), WriteMask::channel(i), comp);
                }
                let (sa, _) = lv.to_src()?;
                self.asm.mul(FpReg::r(dst), mask, sa, FpSrc::r(inv));
                self.regs.free_scratch(inv);
            }
            BinaryOperator::Less => {
                let (sa, sb, s) = self.resolve_pair(&lv, &rv)?;
                scratch = s;
                self.asm.slt(FpReg::r(dst), mask, sa, sb);
            }
            BinaryOperator::LessEqual => {
                let (sa, sb, s) = self.resolve_pair(&lv, &rv)?;
                scratch = s;
                self.asm.sle(FpReg::r(dst), mask, sa, sb);
            }
            BinaryOperator::Greater => {
                let (sa, sb, s) = self.resolve_pair(&lv, &rv)?;
                scratch = s;
                self.asm.sgt(FpReg::r(dst), mask, sa, sb);
            }
            BinaryOperator::GreaterEqual => {
                let (sa, sb, s) = self.resolve_pair(&lv, &rv)?;
                scratch = s;
                self.asm.sge(FpReg::r(dst), mask, sa, sb);
            }
            BinaryOperator::Equal => {
                let (sa, sb, s) = self.resolve_pair(&lv, &rv)?;
                scratch = s;
                self.asm.seq(FpReg::r(dst), mask, sa, sb);
            }
            BinaryOperator::NotEqual => {
                let (sa, sb, s) = self.resolve_pair(&lv, &rv)?;
                scratch = s;
                self.asm.sne(FpReg::r(dst), mask, sa, sb);
            }
            other => return Err(format!("unsupported FP binary operator: {other:?}")),
        }
        if let Some(r) = scratch {
            self.regs.free_scratch(r);
        }
        Ok(FpVal::temp(dst, out_w))
    }

    fn eval_math(
        &mut self,
        fun: MathFunction,
        arg: Handle<Expression>,
        arg1: Option<Handle<Expression>>,
        arg2: Option<Handle<Expression>>,
    ) -> Result<FpVal, String> {
        let a = self.get_expr(arg)?;
        let w = a.width().ok_or("expected scalar/vector argument to FP math fn")?;
        let mask = WriteMask::first(w);

        match fun {
            MathFunction::Abs => a.absed(),
            MathFunction::Floor => {
                let dst = self.alloc_temp()?;
                let (sa, _) = a.to_src()?;
                self.asm.flr(FpReg::r(dst), mask, sa);
                Ok(FpVal::temp(dst, w))
            }
            MathFunction::Fract => {
                let dst = self.alloc_temp()?;
                let (sa, _) = a.to_src()?;
                self.asm.frc(FpReg::r(dst), mask, sa);
                Ok(FpVal::temp(dst, w))
            }
            MathFunction::Min => {
                let b = self.get_expr(arg1.ok_or("min missing arg1")?)?;
                let dst = self.alloc_temp()?;
                let (sa, sb, s) = self.resolve_pair(&a, &b)?;
                self.asm.min(FpReg::r(dst), mask, sa, sb);
                if let Some(r) = s {
                    self.regs.free_scratch(r);
                }
                Ok(FpVal::temp(dst, w))
            }
            MathFunction::Max => {
                let b = self.get_expr(arg1.ok_or("max missing arg1")?)?;
                let dst = self.alloc_temp()?;
                let (sa, sb, s) = self.resolve_pair(&a, &b)?;
                self.asm.max(FpReg::r(dst), mask, sa, sb);
                if let Some(r) = s {
                    self.regs.free_scratch(r);
                }
                Ok(FpVal::temp(dst, w))
            }
            MathFunction::Clamp => {
                let lo = self.get_expr(arg1.ok_or("clamp missing min")?)?;
                let hi = self.get_expr(arg2.ok_or("clamp missing max")?)?;
                let t = self.alloc_temp()?;
                let (sa, slo, s) = self.resolve_pair(&a, &lo)?;
                self.asm.max(FpReg::r(t), mask, sa, slo);
                if let Some(r) = s {
                    self.regs.free_scratch(r);
                }
                let dst = self.alloc_temp()?;
                let (shi, _) = hi.to_src()?;
                self.asm.min(FpReg::r(dst), mask, FpSrc::r(t), shi);
                self.regs.free_scratch(t);
                Ok(FpVal::temp(dst, w))
            }
            MathFunction::Saturate => {
                let dst = self.alloc_temp()?;
                let (sa, _) = a.to_src()?;
                self.asm.emit(
                    FpOp::Mov,
                    FpReg::r(dst),
                    mask,
                    true,
                    0,
                    sa,
                    FpSrc::ZERO_REG,
                    FpSrc::ZERO_REG,
                );
                Ok(FpVal::temp(dst, w))
            }
            MathFunction::SmoothStep => {
                // smoothstep(edge0, edge1, x): t = saturate((x - e0) / (e1 - e0)); t*t*(3 - 2*t)
                let e1 = self.get_expr(arg1.ok_or("smoothstep missing edge1")?)?;
                let x = self.get_expr(arg2.ok_or("smoothstep missing x")?)?;
                let neg_e0 = a.negated()?;
                let num = self.alloc_temp()?;
                let (sx, sne0, s1) = self.resolve_pair(&x, &neg_e0)?;
                self.asm.add(FpReg::r(num), mask, sx, sne0);
                if let Some(r) = s1 {
                    self.regs.free_scratch(r);
                }
                let den = self.alloc_temp()?;
                let (se1, sne0b, s2) = self.resolve_pair(&e1, &neg_e0)?;
                self.asm.add(FpReg::r(den), mask, se1, sne0b);
                if let Some(r) = s2 {
                    self.regs.free_scratch(r);
                }
                let inv = self.alloc_temp()?;
                for i in 0..w {
                    self.asm.rcp(
                        FpReg::r(inv),
                        WriteMask::channel(i),
                        FpSrc::r(den).swz(Swizzle::splat(i)),
                    );
                }
                self.regs.free_scratch(den);
                let t = self.alloc_temp()?;
                self.asm.emit(
                    FpOp::Mul,
                    FpReg::r(t),
                    mask,
                    true,
                    0,
                    FpSrc::r(num),
                    FpSrc::r(inv),
                    FpSrc::ZERO_REG,
                );
                self.regs.free_scratch(num);
                self.regs.free_scratch(inv);
                let poly = self.alloc_temp()?;
                self.asm
                    .mul(FpReg::r(poly), mask, FpSrc::r(t), FpSrc::const4([-2.0; 4]));
                self.asm
                    .add(FpReg::r(poly), mask, FpSrc::r(poly), FpSrc::const4([3.0; 4]));
                let t2 = self.alloc_temp()?;
                self.asm.mul(FpReg::r(t2), mask, FpSrc::r(t), FpSrc::r(t));
                self.regs.free_scratch(t);
                let dst = self.alloc_temp()?;
                self.asm.mul(FpReg::r(dst), mask, FpSrc::r(t2), FpSrc::r(poly));
                self.regs.free_scratch(t2);
                self.regs.free_scratch(poly);
                Ok(FpVal::temp(dst, w))
            }
            MathFunction::Fma => {
                let b = self.get_expr(arg1.ok_or("fma missing arg1")?)?;
                let c = self.get_expr(arg2.ok_or("fma missing arg2")?)?;
                let dst = self.alloc_temp()?;
                let (sa, sb, sc, [s1, s2]) = self.resolve_triple(&a, &b, &c)?;
                self.asm.mad(FpReg::r(dst), mask, sa, sb, sc);
                if let Some(r) = s1 {
                    self.regs.free_scratch(r);
                }
                if let Some(r) = s2 {
                    self.regs.free_scratch(r);
                }
                Ok(FpVal::temp(dst, w))
            }
            MathFunction::Mix => {
                // WGSL mix(a, b, t) = a + t * (b - a).
                // Real PS3 RSX silicon does not implement NV30 `LRP` (0x1F), so lower
                // to native `ADD` + `MAD` just like `sce-cgc`.
                let b = self.get_expr(arg1.ok_or("mix missing arg1")?)?;
                let t = self.get_expr(arg2.ok_or("mix missing arg2")?)?;
                let t = if t.width() == Some(1) && w > 1 {
                    t.with_swz(Swizzle::XXXX, w)?
                } else {
                    t
                };
                let neg_a = a.negated()?;
                let diff = self.alloc_temp()?;
                let (sb, sna, s1) = self.resolve_pair(&b, &neg_a)?;
                self.asm.add(FpReg::r(diff), mask, sb, sna);
                if let Some(r) = s1 {
                    self.regs.free_scratch(r);
                }
                let dst = self.alloc_temp()?;
                let (st, sd, sa, [s2, s3]) =
                    self.resolve_triple(&t, &FpVal::temp(diff, w), &a)?;
                self.asm.mad(FpReg::r(dst), mask, st, sd, sa);
                self.regs.free_scratch(diff);
                if let Some(r) = s2 {
                    self.regs.free_scratch(r);
                }
                if let Some(r) = s3 {
                    self.regs.free_scratch(r);
                }
                Ok(FpVal::temp(dst, w))
            }
            MathFunction::Dot => {
                let b = self.get_expr(arg1.ok_or("dot missing arg1")?)?;
                let dst = self.alloc_temp()?;
                let (sa, sb, s) = self.resolve_pair(&a, &b)?;
                match w {
                    2 => {
                        let prod = self.alloc_temp()?;
                        self.asm.mul(FpReg::r(prod), WriteMask::XY, sa, sb);
                        self.asm.add(
                            FpReg::r(dst),
                            WriteMask::X,
                            FpSrc::r(prod).swz(Swizzle::XXXX),
                            FpSrc::r(prod).swz(Swizzle::YYYY),
                        );
                        self.regs.free_scratch(prod);
                    }
                    3 => {
                        self.asm.dp3(FpReg::r(dst), WriteMask::X, sa, sb);
                    }
                    4 => {
                        self.asm.dp4(FpReg::r(dst), WriteMask::X, sa, sb);
                    }
                    _ => return Err("dot requires vec2/vec3/vec4".to_string()),
                }
                if let Some(r) = s {
                    self.regs.free_scratch(r);
                }
                Ok(FpVal::temp(dst, 1).with_swz(Swizzle::XXXX, 1)?)
            }
            MathFunction::Normalize => {
                let dst = self.alloc_temp()?;
                if w == 3 {
                    let (sa, _) = a.to_src()?;
                    self.asm.nrm(FpReg::r(dst), WriteMask::XYZ, sa);
                    return Ok(FpVal::temp(dst, 3));
                }
                let a_tmp = self.materialize_temp(&a)?;
                let a_reg = a_tmp.temp_reg();
                let sa = a_tmp.to_src()?.0;
                let dot = self.alloc_temp()?;
                match w {
                    4 => {
                        self.asm.dp4(FpReg::r(dot), WriteMask::X, sa, sa);
                    }
                    2 => {
                        let prod = self.alloc_temp()?;
                        self.asm.mul(FpReg::r(prod), WriteMask::XY, sa, sa);
                        self.asm.add(
                            FpReg::r(dot),
                            WriteMask::X,
                            FpSrc::r(prod).swz(Swizzle::XXXX),
                            FpSrc::r(prod).swz(Swizzle::YYYY),
                        );
                        self.regs.free_scratch(prod);
                    }
                    _ => return Err("normalize requires vector".to_string()),
                }
                let rsq = self.alloc_temp()?;
                self.asm.rsq(FpReg::r(rsq), WriteMask::X, FpSrc::r(dot).swz(Swizzle::XXXX));
                self.regs.free_scratch(dot);
                self.asm.mul(FpReg::r(dst), mask, sa, FpSrc::r(rsq).swz(Swizzle::XXXX));
                self.regs.free_scratch(rsq);
                if let Some(r) = a_reg {
                    self.regs.free_scratch(r);
                }
                Ok(FpVal::temp(dst, w))
            }
            MathFunction::Length | MathFunction::Distance => {
                let vec_val = if fun == MathFunction::Distance {
                    let b = self.get_expr(arg1.ok_or("distance missing arg1")?)?;
                    let neg_b = b.negated()?;
                    let diff = self.alloc_temp()?;
                    let (sa, snb, s) = self.resolve_pair(&a, &neg_b)?;
                    self.asm.add(FpReg::r(diff), mask, sa, snb);
                    if let Some(r) = s {
                        self.regs.free_scratch(r);
                    }
                    FpVal::temp(diff, w)
                } else {
                    self.materialize_temp(&a)?
                };
                let vec_reg = vec_val.temp_reg();
                let sa = vec_val.to_src()?.0;
                let dot = self.alloc_temp()?;
                match w {
                    3 => {
                        self.asm.dp3(FpReg::r(dot), WriteMask::X, sa, sa);
                    }
                    4 => {
                        self.asm.dp4(FpReg::r(dot), WriteMask::X, sa, sa);
                    }
                    2 => {
                        let prod = self.alloc_temp()?;
                        self.asm.mul(FpReg::r(prod), WriteMask::XY, sa, sa);
                        self.asm.add(
                            FpReg::r(dot),
                            WriteMask::X,
                            FpSrc::r(prod).swz(Swizzle::XXXX),
                            FpSrc::r(prod).swz(Swizzle::YYYY),
                        );
                        self.regs.free_scratch(prod);
                    }
                    _ => {
                        let dst = self.alloc_temp()?;
                        self.asm.mov(FpReg::r(dst), WriteMask::X, sa.abs());
                        self.regs.free_scratch(dot);
                        if let Some(r) = vec_reg {
                            self.regs.free_scratch(r);
                        }
                        return FpVal::temp(dst, 1).with_swz(Swizzle::XXXX, 1);
                    }
                }
                if let Some(r) = vec_reg {
                    self.regs.free_scratch(r);
                }
                let rsq = self.alloc_temp()?;
                self.asm.rsq(FpReg::r(rsq), WriteMask::X, FpSrc::r(dot).swz(Swizzle::XXXX));
                self.regs.free_scratch(dot);
                let dst = self.alloc_temp()?;
                self.asm.rcp(FpReg::r(dst), WriteMask::X, FpSrc::r(rsq).swz(Swizzle::XXXX));
                self.regs.free_scratch(rsq);
                Ok(FpVal::temp(dst, 1).with_swz(Swizzle::XXXX, 1)?)
            }
            MathFunction::Sin
            | MathFunction::Cos
            | MathFunction::Exp2
            | MathFunction::Log2
            | MathFunction::InverseSqrt
            | MathFunction::Sqrt => {
                let dst = self.alloc_temp()?;
                for i in 0..w {
                    let comp = a.with_swz(Swizzle::splat(i), 1)?.to_src()?.0;
                    let ch = WriteMask::channel(i);
                    match fun {
                        MathFunction::Sin => {
                            self.asm.sin(FpReg::r(dst), ch, comp);
                        }
                        MathFunction::Cos => {
                            self.asm.cos(FpReg::r(dst), ch, comp);
                        }
                        MathFunction::Exp2 => {
                            self.asm.ex2(FpReg::r(dst), ch, comp);
                        }
                        MathFunction::Log2 => {
                            self.asm.lg2(FpReg::r(dst), ch, comp);
                        }
                        MathFunction::InverseSqrt => {
                            self.asm.rsq(FpReg::r(dst), ch, comp);
                        }
                        MathFunction::Sqrt => {
                            let rsq = self.alloc_temp()?;
                            self.asm.rsq(FpReg::r(rsq), WriteMask::X, comp);
                            self.asm.rcp(FpReg::r(dst), ch, FpSrc::r(rsq).swz(Swizzle::XXXX));
                            self.regs.free_scratch(rsq);
                        }
                        _ => unreachable!(),
                    }
                }
                Ok(FpVal::temp(dst, w))
            }
            MathFunction::Pow => {
                let b = self.get_expr(arg1.ok_or("pow missing arg1")?)?;
                let dst = self.alloc_temp()?;
                for i in 0..w {
                    let va = a.with_swz(Swizzle::splat(i), 1)?;
                    let vb = b.with_swz(Swizzle::splat(i), 1)?;
                    let (sa, sb, s) = self.resolve_pair(&va, &vb)?;
                    self.asm.pow(FpReg::r(dst), WriteMask::channel(i), sa, sb);
                    if let Some(r) = s {
                        self.regs.free_scratch(r);
                    }
                }
                Ok(FpVal::temp(dst, w))
            }
            MathFunction::Step => {
                let x = self.get_expr(arg1.ok_or("step missing arg1")?)?;
                let dst = self.alloc_temp()?;
                let (sx, se, s) = self.resolve_pair(&x, &a)?;
                self.asm.sge(FpReg::r(dst), mask, sx, se);
                if let Some(r) = s {
                    self.regs.free_scratch(r);
                }
                Ok(FpVal::temp(dst, w))
            }
            other => Err(format!("unsupported FP math function: {other:?}")),
        }
    }
}

pub fn compile_wgsl_fp(source: &str, entry: Option<&str>) -> Result<FpOutput, String> {
    let module = parse_and_validate(source)?;
    let func = find_entry_point(&module, ShaderStage::Fragment, entry)?;
    let mut asm = FpAsm::new();
    let mut regs = RegPool::new(1, 48);
    {
        let mut lowerer = FpLowerer::new(&module, func, &mut asm, &mut regs, None);
        lowerer.lower_block(&func.body)?;
        lowerer.release_frame();
    }
    let attribute_input_mask = asm.attribute_input_mask();
    let texcoords = asm.texcoords();
    let texcoords_2d = asm.texcoords_2d();
    let control = asm.control();
    let registers = asm.registers();
    let words = asm.finish();
    Ok(FpOutput {
        words,
        attribute_input_mask,
        texcoords,
        texcoords_2d,
        control,
        registers,
    })
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::{compile_wgsl_fp, compile_wgsl_vp};

    #[test]
    fn compiles_mvp_color_vertex_and_fragment_wgsl() {
        let wgsl = r#"
            @group(0) @binding(0)
            var<uniform> mvp: mat4x4<f32>;

            struct VsOut {
                @builtin(position) pos: vec4<f32>,
                @location(0) color: vec4<f32>,
            };

            @vertex
            fn vs_main(
                @location(0) pos: vec4<f32>,
                @location(3) color: vec4<f32>,
            ) -> VsOut {
                var out: VsOut;
                out.pos = mvp * pos;
                out.color = color;
                return out;
            }

            @fragment
            fn fs_main(@location(0) color: vec4<f32>) -> @location(0) vec4<f32> {
                return color;
            }
        "#;

        let vp = compile_wgsl_vp(wgsl, None, 256).expect("VP compile failed");
        // Inputs: v0 (bit 0) and v3 (bit 3) => 0x0009
        assert_eq!(vp.attribute_input_mask, 0x0009);
        // Outputs: HPOS (bit 0) and TEX0 (bit 14) => 0x4001
        assert_eq!(vp.attribute_output_mask, 0x4001);
        assert!(vp.instruction_count >= 5);

        let fp = compile_wgsl_fp(wgsl, None).expect("FP compile failed");
        // Input: TEX0 (bit 14) => 0x4000
        assert_eq!(fp.attribute_input_mask, 0x4000);
        assert_eq!(fp.texcoords, 0x0001);
        assert_eq!(fp.control, 0x0440);
    }

    #[test]
    fn compiles_textured_wgsl_with_math_and_literals() {
        let wgsl = r#"
            @group(0) @binding(0) var tex0: texture_2d<f32>;
            @group(0) @binding(1) var samp0: sampler;

            struct VsOut {
                @builtin(position) pos: vec4<f32>,
                @location(0) uv: vec2<f32>,
            };

            @vertex
            fn vs_main(@location(0) pos: vec3<f32>, @location(8) uv: vec2<f32>) -> VsOut {
                return VsOut(vec4<f32>(pos, 1.0), uv);
            }

            @fragment
            fn fs_main(@location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {
                let c = textureSample(tex0, samp0, uv);
                return mix(c, vec4<f32>(1.0, 0.5, 0.25, 1.0), 0.5);
            }
        "#;

        let vp = compile_wgsl_vp(wgsl, None, 0).expect("VP compile failed");
        assert_eq!(vp.attribute_input_mask, 0x0101);
        assert_eq!(vp.attribute_output_mask, 0x4001);

        let fp = compile_wgsl_fp(wgsl, None).expect("FP compile failed");
        assert_eq!(fp.attribute_input_mask, 0x4000);
        assert_eq!(fp.texcoords, 0x0001);
        assert_eq!(fp.texcoords_2d, 0x0001);
        assert!(fp.words.len() >= 8);
    }
}
