#![no_std]
#![no_main]

use ps3::println;
use ps3::rsx::{
    video, wgsl_fp, wgsl_vp, ClearMask, ClipPlane, Compare, CompiledFp, CompiledVp, Context,
    DepthEncoding, Error, FlipMode, LabelStage, Location, PolygonMode, Primitive, Swapchain,
    VertexAttribute, VertexType, Viewport,
};
use ps3::sys::{sys_memory_allocate, SYS_MEMORY_PAGE_SIZE_1M};

const MIB: usize = 1024 * 1024;
const IO_SIZE: usize = MIB;

// Fullscreen quad (two triangles): [x, y, z, w, u, v] per vertex.
// RSX NDC has y = +1 at top and y = -1 at bottom, so v = 1 is top and v = 0 is bottom.
const FULLSCREEN_QUAD: [f32; 36] = [
    // Triangle 1
    -1.0, -1.0, 0.0, 1.0, 0.0, 0.0,
     1.0, -1.0, 0.0, 1.0, 1.0, 0.0,
     1.0,  1.0, 0.0, 1.0, 1.0, 1.0,
    // Triangle 2
    -1.0, -1.0, 0.0, 1.0, 0.0, 0.0,
     1.0,  1.0, 0.0, 1.0, 1.0, 1.0,
    -1.0,  1.0, 0.0, 1.0, 0.0, 1.0,
];

#[ps3::main]
fn main() -> i32 {
    match run() {
        Ok(()) => 0,
        Err(error) => {
            println!("RSX snowfall failed: {:?}", error);
            1
        }
    }
}

fn run() -> Result<(), Error> {
    let vp = wgsl_vp!(const_base = 256, include "src/snowfall.wgsl");
    let fp = wgsl_fp!(include "src/snowfall.wgsl");

    // Real PS3 LV2 `sys_rsx_context_iomap` requires the RSX I/O buffer to be
    // backed by 1 MiB pages (not 64 KiB `.bss` pages), otherwise `cellGcmInitBody`
    // returns `0x80010002` (`CELL_EINVAL`).
    let io_ptr = unsafe { sys_memory_allocate(IO_SIZE, SYS_MEMORY_PAGE_SIZE_1M) }
        .map_err(Error::Firmware)?;
    let io_slice: &'static mut [u8] =
        unsafe { core::slice::from_raw_parts_mut(io_ptr, IO_SIZE) };

    let mut context = unsafe { Context::init(64 * 1024, io_slice)? };
    let config = context.configuration();
    let output = video::Output::Primary;
    let mut mode = output.state(0)?.display_mode;

    // Prefer the highest HD resolution supported by the display (1080p -> 720p -> current).
    // On DEX launched via LOAD_EXT (without a PARAM.SFO), the initial state defaults to 480p.
    // const CELL_VIDEO_OUT_RESOLUTION_1080: u8 = 1;
    const CELL_VIDEO_OUT_RESOLUTION_720: u8 = 2;
    const CELL_VIDEO_OUT_ASPECT_AUTO: u8 = 0;

    // 1080p disabled due to it being too laggy
    for res_id in [/* CELL_VIDEO_OUT_RESOLUTION_1080, */CELL_VIDEO_OUT_RESOLUTION_720] {
        if output.supports(res_id, CELL_VIDEO_OUT_ASPECT_AUTO).unwrap_or(false) {
            mode.resolution_id = res_id;
            mode.aspect = CELL_VIDEO_OUT_ASPECT_AUTO;
            break;
        }
    }

    let mut vram = unsafe { context.local_arena(0..config.local_size)? };
    let mut display = unsafe { Swapchain::new(&mut context, &mut vram, output, mode, [0, 1])? };
    let size = display
        .back_buffer()
        .ok_or(Error::InvalidContext)?
        .resolution();
    let depth = vram.allocate(
        display
            .back_buffer()
            .ok_or(Error::InvalidContext)?
            .storage()
            .size(),
        64,
    )?;

    let mut vertices = vram.allocate(core::mem::size_of_val(&FULLSCREEN_QUAD) as u32, 16)?;
    let fp_bytes = core::mem::size_of_val(&fp.words) as u32;
    let mut fragment_code = vram.allocate(fp_bytes.max(64), 64)?;
    let mut frame_done = unsafe { context.label(128)? };

    println!(
        "=== PS3 RSX WGSL Snowfall ({}x{}) | VP: {} insns, {} regs | FP: {} words, {} regs ===",
        size.width,
        size.height,
        vp.instruction_count,
        vp.registers,
        fp.words.len(),
        fp.registers,
    );

    context.set_flip_mode(FlipMode::VSync);

    unsafe {
        vertices.write(0, bytes_of(&FULLSCREEN_QUAD))?;
        context.load_compiled_vertex_program(0, &vp)?;
        context.load_compiled_fragment_program(&mut fragment_code, &fp)?;
        // Ensure CPU writes to VRAM (`vertices` + `fragment_code`) are flushed
        // out of PPU store buffers before the RSX fetches them.
        core::arch::asm!("sync", options(nostack, preserves_flags));
        context.set_cull_enabled(false)?;
        context.set_blend(None)?;
        context.set_alpha_test(None)?;
        context.set_stencil_test_enabled(false)?;
        context.set_depth_bounds(None)?;
        context.set_depth_encoding(DepthEncoding::Fixed)?;
        context.set_depth_clip(true, false, false)?;
        context.set_polygon_mode(PolygonMode::Fill, PolygonMode::Fill)?;
        context.set_user_clip_planes([ClipPlane::Disabled; 6])?;
        context.set_vertex_data_base(0, 0)?;
        context.set_primitive_restart(None)?;
        context.set_vertex_program_start_slot(0)?;
    }

    let viewport = Viewport::for_surface(size.width, size.height);
    let aspect = f32::from(size.width) / f32::from(size.height);
    let mut frame: u32 = 0;

    loop {
        let time = (frame as f32) / 60.0;
        let back = display.back_buffer().ok_or(Error::InvalidContext)?;
        let surface = back.surface(&depth)?;

        unsafe {
            context.set_surface(&surface)?;
            context.set_viewport(&viewport)?;
            context.set_scissor(viewport.rect)?;
            context.set_depth_state(false, false)?;
            context.set_depth_compare(Compare::LessEqual)?;
            context.set_color_mask([true; 4])?;
            context.set_clear_color(0xff08_1028)?;
            // Slot 0: vec4<f32> position, Slot 1: vec2<f32> uv (stride = 24 bytes)
            context.set_vertex_attribute(VertexAttribute {
                slot: 0,
                components: 4,
                format: VertexType::F32,
                stride: 24,
                frequency: 0,
                location: Location::Local,
                offset: vertices.offset(),
            })?;
            context.set_vertex_attribute(VertexAttribute {
                slot: 1,
                components: 2,
                format: VertexType::F32,
                stride: 24,
                frequency: 0,
                location: Location::Local,
                offset: vertices.offset() + 16,
            })?;
            context.refresh_fragment_program(fragment_code.location(), fragment_code.offset())?;
            context.set_vertex_constants(256, &[[time, aspect, 0.0, 0.0]])?;
            context.clear(ClearMask::COLOR)?;
            context.draw_arrays(Primitive::Triangles, 0, 6)?;

            let tag = frame.wrapping_add(1);
            frame_done.write(0);
            context.signal_label(&frame_done, LabelStage::Backend, tag)?;
            context.wait_label(&frame_done, tag)?;
            display.present(&mut context)?;
            context.finish(0x1000_0000u32.wrapping_add(tag), 30_000)?;
        }

        frame_done.wait(frame.wrapping_add(1), 30_000)?;
        display.wait(&context, 30_000)?;

        frame = frame.wrapping_add(1);
        if frame == 1 {
            if let Some(front) = display.front_buffer() {
                let cx = u32::from(size.width) / 2;
                let cy = u32::from(size.height) / 2;
                if let Ok(center) =
                    unsafe { front.storage().read_word(front.pitch() * cy + cx * 4) }
                {
                    println!("RSX WGSL Snowfall frame 1 center pixel: 0x{:08x}", center);
                }
            }
        }
        if frame.is_multiple_of(300) {
            println!("RSX WGSL Snowfall: frame {} (t={:.1}s)", frame, time);
        }
    }
}

fn bytes_of<T>(values: &[T]) -> &[u8] {
    unsafe { core::slice::from_raw_parts(values.as_ptr().cast(), core::mem::size_of_val(values)) }
}
