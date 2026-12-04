//! The PlayStation 3 RSX graphics interface.
//!
//! The `rsx` feature links the firmware's GCM imports. Use `moldier patch`
//! to finalize the executable's import table.

mod commands;
mod context;
mod display;
mod draw;
mod event;
pub mod gtf;
mod memory;
pub mod methods;
mod pipeline;
pub mod raw;
pub mod shader;
mod sync;
mod texture;
mod tiled;
mod transfer;
pub mod types;
pub mod video;

pub use commands::{ClearMask, PixelCenter, WindowOrigin};
pub use context::{
    CommandRecorder, Context, DefaultFifoMode, Error, FlipMode, Method, RecordedCommands,
    SystemMode,
};
pub use display::{Framebuffer, Swapchain};
pub use draw::{
    ImmediateVertex, IndexType, Location, Primitive, Rect, VertexAttribute, VertexType, Viewport,
};
pub use event::{Event, EventCallback};
pub use memory::{Buffer, IoBuffer, LocalArena};
pub use pipeline::{
    Blend, BlendChannel, BlendEquation, BlendFactor, ClipPlane, Compare, CullFace, DepthEncoding,
    FaceWinding, FogMode, LogicOp, PointSpriteR, PolygonMode, ShadeModel, StencilAction,
    StencilFace,
};
pub use ps3_macros::{rsx_fp, rsx_vp};
#[cfg(feature = "rsx-wgsl")]
pub use ps3_macros::{wgsl_fp, wgsl_vp};
pub use ps3_rsx_asm::{
    CompiledFp, CompiledVp, FpAsm, FpOp, FpReg, FpSrc, Swizzle, VpAsm, VpDst, VpScaOp, VpSrc,
    VpVecOp, WriteMask,
};
pub use sync::{Label, LabelStage, ReportKind, ReportSlot};
pub use texture::{
    AnisotropicSpacing, AnisotropicSpread, BorderSource, MagFilter, MinFilter, Sampler,
    SignedRemap, TextureChannel, TextureComponent, TextureCoordinates, TextureFormat,
    TextureLayout, TextureOptions, TextureRemap, TextureRemapOrder, VertexTextureChannels,
    WrapMode,
};
pub use tiled::{
    Antialias, DepthFormat, Tile, TileCompression, ZCull, ZCullDirection, ZCullFormat,
};
pub use transfer::{
    ImageCopyTarget, ImagePixelSize, ScaleTarget, TransferConversion, TransferDataFormat,
    TransferInterpolation, TransferMemory, TransferOperation, TransferOrigin, TransferScaleFormat,
    TransferSurfaceFormat,
};
pub use types::*;
pub use video::EventFrequency;
