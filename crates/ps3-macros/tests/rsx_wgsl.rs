#![cfg(feature = "rsx-wgsl")]

use ps3_macros::{wgsl_fp, wgsl_vp};
use ps3_rsx_asm::{CompiledFp, CompiledVp};

#[test]
fn wgsl_macros_compile_mvp_color_pipeline() {
    let vp = wgsl_vp!(
        const_base = 256,
        r#"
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
        "#
    );

    let fp = wgsl_fp!(
        r#"
        @fragment
        fn fs_main(@location(0) color: vec4<f32>) -> @location(0) vec4<f32> {
            return color;
        }
        "#
    );

    let vp: CompiledVp<_> = vp;
    let fp: CompiledFp<_> = fp;

    assert_eq!(vp.attribute_input_mask, 0x0009);
    assert_eq!(vp.attribute_output_mask, 0x4001);
    assert!(vp.instruction_count >= 5);

    assert_eq!(fp.attribute_input_mask, 0x4000);
    assert_eq!(fp.texcoords, 0x0001);
    assert_eq!(fp.control, 0x0440);
}

#[test]
fn wgsl_macros_compile_textured_shader_and_entry_selection() {
    let vp = wgsl_vp!(
        entry = "vs_tex",
        r#"
        struct VsOut {
            @builtin(position) pos: vec4<f32>,
            @location(0) uv: vec2<f32>,
        };

        @vertex
        fn vs_tex(@location(0) pos: vec3<f32>, @location(8) uv: vec2<f32>) -> VsOut {
            return VsOut(vec4<f32>(pos, 1.0), uv);
        }

        @vertex
        fn vs_unused(@location(0) pos: vec4<f32>) -> @builtin(position) vec4<f32> {
            return pos;
        }
        "#
    );

    let fp = wgsl_fp!(
        r#"
        @group(0) @binding(0) var tex0: texture_2d<f32>;
        @group(0) @binding(1) var samp0: sampler;

        @fragment
        fn fs_tex(@location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {
            let s = textureSample(tex0, samp0, uv);
            return saturate(s * 0.5 + vec4<f32>(0.25, 0.25, 0.25, 1.0));
        }
        "#
    );

    assert_eq!(vp.attribute_input_mask, 0x0101);
    assert_eq!(vp.attribute_output_mask, 0x4001);

    assert_eq!(fp.attribute_input_mask, 0x4000);
    assert_eq!(fp.texcoords, 0x0001);
    assert_eq!(fp.texcoords_2d, 0x0001);
    assert_eq!(fp.control, 0x0440);
}

#[test]
fn wgsl_macros_compile_snowfall_shader_with_register_recycling() {
    let vp = wgsl_vp!(
        const_base = 256,
        include "../../examples/rsx-snowfall/src/snowfall.wgsl"
    );
    let fp = wgsl_fp!(include "../../examples/rsx-snowfall/src/snowfall.wgsl");

    assert_eq!(vp.attribute_input_mask, 0x0003);
    assert_eq!(vp.attribute_output_mask, 0xc001);
    assert_eq!(fp.attribute_input_mask, 0xc000);
    assert_eq!(fp.texcoords, 0x0003);
    assert!(
        fp.registers <= 24,
        "expected register recycling to keep FP registers compact, got {}",
        fp.registers
    );

    // Execute the compiled RSX FP microcode in a software NV40 FP interpreter!
    let eval_fp = |uv: [f32; 4], time_aspect: [f32; 4]| -> [f32; 4] {
        let mut regs = [[0.0f32; 4]; 48];
        let mut ip = 0usize;
        let words = &fp.words;
        while ip + 4 <= words.len() {
            let w0 = words[ip].rotate_right(16);
            let w1 = words[ip + 1].rotate_right(16);
            let w2 = words[ip + 2].rotate_right(16);
            let w3 = words[ip + 3].rotate_right(16);
            ip += 4;

            let end = (w0 & 1) != 0;
            let dst_idx = ((w0 >> 1) & 0x3F) as usize;
            let mask = (w0 >> 9) & 0xF; // X=1, Y=2, Z=4, W=8
            let in_attr = (w0 >> 13) & 0xF;
            let op = (w0 >> 24) & 0x3F;
            let sat = (w0 >> 31) != 0;

            let has_const = (w1 & 3) == 2 || (w2 & 3) == 2 || (w3 & 3) == 2;
            let embedded = if has_const {
                let c = [
                    f32::from_bits(words[ip].rotate_right(16)),
                    f32::from_bits(words[ip + 1].rotate_right(16)),
                    f32::from_bits(words[ip + 2].rotate_right(16)),
                    f32::from_bits(words[ip + 3].rotate_right(16)),
                ];
                ip += 4;
                c
            } else {
                [0.0; 4]
            };

            let read_src = |w: u32, check_abs: bool| -> [f32; 4] {
                let kind = w & 3;
                let base = match kind {
                    0 => regs[((w >> 2) & 0x3F) as usize],
                    1 => match in_attr {
                        4 => uv,
                        5 => time_aspect,
                        _ => [0.0; 4],
                    },
                    2 => embedded,
                    _ => [0.0; 4],
                };
                let swz = (w >> 9) & 0xFF;
                let sx = (swz & 3) as usize;
                let sy = ((swz >> 2) & 3) as usize;
                let sz = ((swz >> 4) & 3) as usize;
                let sw = ((swz >> 6) & 3) as usize;
                let mut v = [base[sx], base[sy], base[sz], base[sw]];
                if check_abs && ((w >> 29) & 1) != 0 {
                    for x in &mut v {
                        *x = x.abs();
                    }
                }
                if ((w >> 17) & 1) != 0 {
                    for x in &mut v {
                        *x = -*x;
                    }
                }
                v
            };

            let s0 = read_src(w1, true);
            let s1 = read_src(w2, true);
            let s2 = read_src(w3, matches!(op, 0x04 | 0x1F));

            let mut out = [0.0f32; 4];
            match op {
                0x01 => out = s0,
                0x02 => {
                    for i in 0..4 {
                        out[i] = s0[i] * s1[i];
                    }
                }
                0x03 => {
                    for i in 0..4 {
                        out[i] = s0[i] + s1[i];
                    }
                }
                0x04 => {
                    for i in 0..4 {
                        out[i] = s0[i] * s1[i] + s2[i];
                    }
                }
                0x05 => {
                    let d = s0[0] * s1[0] + s0[1] * s1[1] + s0[2] * s1[2];
                    out = [d; 4];
                }
                0x06 => {
                    let d = s0[0] * s1[0] + s0[1] * s1[1] + s0[2] * s1[2] + s0[3] * s1[3];
                    out = [d; 4];
                }
                0x08 => {
                    for i in 0..4 {
                        out[i] = s0[i].min(s1[i]);
                    }
                }
                0x09 => {
                    for i in 0..4 {
                        out[i] = s0[i].max(s1[i]);
                    }
                }
                0x0B => {
                    for i in 0..4 {
                        out[i] = if s0[i] >= s1[i] { 1.0 } else { 0.0 };
                    }
                }
                0x10 => {
                    for i in 0..4 {
                        out[i] = s0[i] - s0[i].floor();
                    }
                }
                0x11 => {
                    for i in 0..4 {
                        out[i] = s0[i].floor();
                    }
                }
                0x1A => out = [1.0 / s0[0]; 4],
                0x1B => out = [1.0 / s0[0].abs().sqrt(); 4],
                0x1F => {
                    for i in 0..4 {
                        out[i] = s0[i] * s1[i] + (1.0 - s0[i]) * s2[i];
                    }
                }
                0x22 => out = [s0[0].cos(); 4],
                0x23 => out = [s0[0].sin(); 4],
                other => panic!("unexpected FP op 0x{other:02x} at word {}", ip - 4),
            }
            if sat {
                for x in &mut out {
                    *x = x.clamp(0.0, 1.0);
                }
            }
            for i in 0..4 {
                if (mask & (1 << i)) != 0 {
                    regs[dst_idx][i] = out[i];
                }
            }
            if end {
                break;
            }
        }
        regs[0]
    };

    let sky = eval_fp([0.5, 0.5, 0.0, 1.0], [1.0, 1280.0 / 720.0, 0.0, 0.0]);
    let moon = eval_fp([0.80, 0.78, 0.0, 1.0], [1.0, 1280.0 / 720.0, 0.0, 0.0]);
    let hill = eval_fp([0.5, 0.05, 0.0, 1.0], [1.0, 1280.0 / 720.0, 0.0, 0.0]);
    assert!(
        fp.words.len() <= 2048,
        "FP must fit within 512 16-byte RSX slots (2048 words), got {} words",
        fp.words.len()
    );
    assert!(sky[2] > 0.05 && sky[3] == 1.0, "sky was {sky:?}");
    assert!(moon[0] > 0.8 && moon[1] > 0.8, "moon was {moon:?}");
    assert!(hill[0] > 0.4 && hill[2] > 0.5, "hill was {hill:?}");
}
