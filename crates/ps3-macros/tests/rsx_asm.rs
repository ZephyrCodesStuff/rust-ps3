#![cfg(feature = "rsx-asm")]

use ps3_macros::{rsx_fp, rsx_vp};
use ps3_rsx_asm::{CompiledFp, CompiledVp};

#[test]
fn rsx_vp_macro_matches_texture_vertex_shader() {
    const TEX_VP: CompiledVp<8> = rsx_vp! {
        mov o_pos, v0;
        mov o_tex0.xy, v8.xyxx;
    };

    assert_eq!(TEX_VP.instruction_count, 2);
    assert_eq!(TEX_VP.attribute_input_mask, 0x0101);
    assert_eq!(TEX_VP.attribute_output_mask, 0x4001);
    assert_eq!(TEX_VP.registers, 1);
    assert_eq!(
        TEX_VP.words,
        [
            0x401f_9c6c,
            0x0040_000d,
            0x8106_c083,
            0x6041_ff80,
            0x401f_9c6c,
            0x0040_0808,
            0x0106_c083,
            0x6041_9f9d,
        ]
    );
}

#[test]
fn rsx_vp_macro_matches_mvp_color_vertex_shader() {
    const MVP_VP: CompiledVp<20> = rsx_vp! {
        dp4 o_pos.w, v0, c259;
        dp4 o_pos.z, v0, c258;
        dp4 o_pos.y, v0, c257;
        dp4 o_pos.x, v0, c256;
        mov o_col0, v3;
    };

    assert_eq!(MVP_VP.instruction_count, 5);
    assert_eq!(MVP_VP.attribute_input_mask, 0x0009);
    assert_eq!(MVP_VP.attribute_output_mask, 0x0003);
    assert_eq!(MVP_VP.registers, 1);
    assert_eq!(
        MVP_VP.words,
        [
            0x401f_9c6c,
            0x01d0_300d,
            0x8106_c0c3,
            0x6040_3f80,
            0x401f_9c6c,
            0x01d0_200d,
            0x8106_c0c3,
            0x6040_5f80,
            0x401f_9c6c,
            0x01d0_100d,
            0x8106_c0c3,
            0x6040_9f80,
            0x401f_9c6c,
            0x01d0_000d,
            0x8106_c0c3,
            0x6041_1f80,
            0x401f_9c6c,
            0x0040_030d,
            0x8106_c083,
            0x6041_ff85,
        ]
    );
}

#[test]
fn rsx_fp_macro_matches_color_and_texture_fragment_shaders() {
    const COLOR_FP: CompiledFp<4> = rsx_fp! {
        mov r0, v_col0;
    };
    const TEX_FP: CompiledFp<4> = rsx_fp! {
        tex r0, v_tex0, tex0;
    };

    assert_eq!(COLOR_FP.attribute_input_mask, 0x0002);
    assert_eq!(COLOR_FP.texcoords, 0);
    assert_eq!(COLOR_FP.registers, 2);
    assert_eq!(
        COLOR_FP.words,
        [0x3e01_0100, 0xc801_1c9d, 0xc800_0001, 0xc800_3fe1]
    );

    assert_eq!(TEX_FP.attribute_input_mask, 0x4000);
    assert_eq!(TEX_FP.texcoords, 0x0001);
    assert_eq!(TEX_FP.texcoords_2d, 0x0001);
    assert_eq!(TEX_FP.registers, 2);
    assert_eq!(
        TEX_FP.words,
        [0x9e01_1700, 0xc801_1c9d, 0xc800_0001, 0xc800_3fe1]
    );
}

#[test]
fn rsx_fp_macro_supports_inline_constants_and_math() {
    const TINT_FP: CompiledFp<12> = rsx_fp! {
        tex r1, v_tex0, tex0;
        mul r0, r1, [1.0, 0.5, 0.25, 1.0];
    };

    assert_eq!(TINT_FP.words.len(), 12);
    assert_eq!(TINT_FP.attribute_input_mask, 0x4000);
    assert_eq!(TINT_FP.texcoords, 0x0001);
    assert_eq!(TINT_FP.registers, 2);
}
