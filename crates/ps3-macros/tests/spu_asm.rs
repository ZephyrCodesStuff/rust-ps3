#![cfg(feature = "spu-asm")]

use ps3_macros::{spu_asm, spu_program};
use ps3_spu_asm::{channels::*, regs::*, SpuAsm};

fn words(bytes: &[u8]) -> Vec<u32> {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .copied()
        .map(u32::from_be_bytes)
        .collect()
}

#[test]
fn macro_matches_builder_for_loop() {
    let mut macro_asm = SpuAsm::new();
    spu_asm! { macro_asm;
        loop_start:
            fa   r3, r3, r4;
            ai   r5, r5, -1;
            brnz r5, loop_start;
            stop 0x2000;
    }

    let mut builder_asm = SpuAsm::new();
    let loop_start = builder_asm.create_label();
    builder_asm
        .bind_label(loop_start)
        .fa(r3, r3, r4)
        .ai(r5, r5, -1)
        .brnz(r5, loop_start)
        .stop(0x2000);

    assert_eq!(macro_asm.finish(), builder_asm.finish());
}

#[test]
fn macro_supports_forward_labels_and_disp_syntax() {
    let mut asm = SpuAsm::new();
    spu_asm! { asm;
        brz  r5, done;
        lqd  r3, 16(r1);
        stqd r3, -16(r1);
        wrch SPU_WrOutMbox, r3;
        done:
            stop 0x2000;
            align_16;
    }

    let w = words(&asm.finish());
    assert_eq!(w.len(), 8);
    // brz r5, +4 words (from insn 0 to insn 4)
    assert_eq!(w[0], 0x2000_0205);
    // lqd r3, 16(r1)
    assert_eq!(w[1], 0x3400_4083);
    // stqd r3, -16(r1)
    assert_eq!(w[2], 0x24FF_C083);
    // wrch SPU_WrOutMbox, r3
    assert_eq!(w[3], 0x21A0_0E03);
    // stop 0x2000
    assert_eq!(w[4], 0x0000_2000);
    // padded with lnop to 16-byte multiple (8 words = 32 bytes)
    assert_eq!(&w[5..], &[0x0020_0000, 0x0020_0000, 0x0020_0000]);
}

#[test]
fn const_spu_program_matches_runtime_assembler() {
    const CONST_PROG: [u8; 32] = spu_program! {
            brz  r5, done;
            lqd  r3, 16(r1);
            stqd r3, -16(r1);
            wrch SPU_WrOutMbox, r3;
        done:
            stop 0x2000;
            align_16;
    };

    let mut runtime = SpuAsm::new();
    spu_asm! { runtime;
            brz  r5, done;
            lqd  r3, 16(r1);
            stqd r3, -16(r1);
            wrch SPU_WrOutMbox, r3;
        done:
            stop 0x2000;
            align_16;
    }

    assert_eq!(CONST_PROG.as_slice(), runtime.finish().as_slice());
}

#[test]
fn const_spu_program_backward_loop_and_numeric_regs() {
    const LOOP_PROG: &[u8] = &spu_program! {
        loop_start:
            fa   3, 3, 4;
            ai   r5, r5, -1;
            brnz r5, loop_start;
            stop 0x2000;
    };

    let w = words(LOOP_PROG);
    assert_eq!(w, [0x5881_0183, 0x1CFF_C285, 0x217F_FF05, 0x0000_2000]);
}

#[test]
fn const_and_runtime_mfc_dma_macros_match() {
    const CONST_DMA: &[u8] = &spu_program! {
        mfc_dma r3, r4, r5, r6, r7, r8;
        mfc_wait_tag r9, r10;
        stop 0x2000;
    };

    let mut asm = SpuAsm::new();
    spu_asm! { asm;
        mfc_dma r3, r4, r5, r6, r7, r8;
        mfc_wait_tag r9, r10;
        stop 0x2000;
    }

    assert_eq!(CONST_DMA, asm.finish().as_slice());
}
