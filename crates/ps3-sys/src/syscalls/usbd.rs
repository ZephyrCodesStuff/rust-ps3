//! Direct CellOS LV2 USB driver syscalls (`sys_usbd_*`, selectors 530–559).
//!
//! These are raw LV2 kernel traps for enumerating USB devices, registering
//! Logical Device Drivers (LDDs), opening endpoint pipes, and performing
//! control, bulk, interrupt, and isochronous transfers without linking
//! `libusbd.sprx`.
//!
//! Slots `552` (`0x228`, tentatively `sys_usbd_enable_wake_on?`), `553`–`555`
//! (`0x229`–`0x22B`, unused `void`), and `557` (`0x22D`, unnamed 5-param) are
//! intentionally omitted because their signatures are undocumented or unused.

use core::ffi::c_void;

const SYS_USBD_INITIALIZE: u64 = 530;
const SYS_USBD_FINALIZE: u64 = 531;
const SYS_USBD_GET_DEVICE_LIST: u64 = 532;
const SYS_USBD_GET_DESCRIPTOR_SIZE: u64 = 533;
const SYS_USBD_GET_DESCRIPTOR: u64 = 534;
const SYS_USBD_REGISTER_LDD: u64 = 535;
const SYS_USBD_UNREGISTER_LDD: u64 = 536;
const SYS_USBD_OPEN_PIPE: u64 = 537;
const SYS_USBD_OPEN_DEFAULT_PIPE: u64 = 538;
const SYS_USBD_CLOSE_PIPE: u64 = 539;
const SYS_USBD_RECEIVE_EVENT: u64 = 540;
const SYS_USBD_DETECT_EVENT: u64 = 541;
const SYS_USBD_ATTACH: u64 = 542;
const SYS_USBD_TRANSFER_DATA: u64 = 543;
const SYS_USBD_ISOCHRONOUS_TRANSFER_DATA: u64 = 544;
const SYS_USBD_GET_TRANSFER_STATUS: u64 = 545;
const SYS_USBD_GET_ISOCHRONOUS_TRANSFER_STATUS: u64 = 546;
const SYS_USBD_GET_DEVICE_LOCATION: u64 = 547;
const SYS_USBD_SEND_EVENT: u64 = 548;
const SYS_USBD_EVENT_PORT_SEND: u64 = 549;
const SYS_USBD_ALLOCATE_MEMORY: u64 = 550;
const SYS_USBD_FREE_MEMORY: u64 = 551;
const SYS_USBD_GET_DEVICE_SPEED: u64 = 556;
const SYS_USBD_UNREGISTER_EXTRA_LDD: u64 = 558;
const SYS_USBD_REGISTER_EXTRA_LDD: u64 = 559;

/// Standard USB 2.0 transfer type values passed to [`sys_usbd_transfer_data`].
pub const USB_TRANSFER_TYPE_CONTROL: u32 = 0;
pub const USB_TRANSFER_TYPE_ISOCHRONOUS: u32 = 1;
pub const USB_TRANSFER_TYPE_BULK: u32 = 2;
pub const USB_TRANSFER_TYPE_INTERRUPT: u32 = 3;

/// Device entry written by [`sys_usbd_get_device_list`].
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct UsbInternalDevice {
    pub port_number: u8,
    pub device_address: u8,
    pub speed: u8,
    pub max_packet_size: u8,
}

assert_layout!(
    UsbInternalDevice,
    4,
    1,
    port_number = 0,
    device_address = 1,
    speed = 2,
    max_packet_size = 3,
);

/// Standard 8-byte USB control transfer setup packet passed to [`sys_usbd_transfer_data`].
///
/// Multi-byte fields use native big-endian PPU byte order (`be_t<u16>` in LV2).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct UsbDeviceRequest {
    pub bm_request_type: u8,
    pub b_request: u8,
    pub w_value: u16,
    pub w_index: u16,
    pub w_length: u16,
}

assert_layout!(
    UsbDeviceRequest,
    8,
    2,
    bm_request_type = 0,
    b_request = 1,
    w_value = 2,
    w_index = 4,
    w_length = 6,
);

/// Isochronous transfer request passed to [`sys_usbd_isochronous_transfer_data`]
/// and [`sys_usbd_get_isochronous_transfer_status`].
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct UsbDeviceIsoRequest {
    /// 32-bit user-space address of the isochronous data buffer.
    pub buf: u32,
    pub start_frame: u32,
    pub num_packets: u32,
    pub packets: [u16; 8],
}

assert_layout!(
    UsbDeviceIsoRequest,
    28,
    4,
    buf = 0,
    start_frame = 4,
    num_packets = 8,
    packets = 12,
);

/// Initializes the LV2 USBD subsystem and writes the client handle to `handle`
/// (Syscall 530 / `0x212`).
///
/// # Safety
///
/// `handle` must be a valid writable pointer to a `u32`.
#[inline]
pub unsafe fn sys_usbd_initialize(handle: *mut u32) -> i32 {
    invoke!(SYS_USBD_INITIALIZE, handle) as i32
}

/// Finalizes the LV2 USBD client `handle` (Syscall 531 / `0x213`).
///
/// # Safety
///
/// `handle` must be a valid USBD handle obtained from [`sys_usbd_initialize`].
#[inline]
pub unsafe fn sys_usbd_finalize(handle: u32) -> i32 {
    invoke!(SYS_USBD_FINALIZE, handle) as i32
}

/// Populates `device_list` with up to `max_devices` attached USB devices
/// (Syscall 532 / `0x214`).
///
/// # Safety
///
/// `device_list` must be writable for `max_devices` elements of [`UsbInternalDevice`].
#[inline]
pub unsafe fn sys_usbd_get_device_list(
    handle: u32,
    device_list: *mut UsbInternalDevice,
    max_devices: u32,
) -> i32 {
    invoke!(SYS_USBD_GET_DEVICE_LIST, handle, device_list, max_devices) as i32
}

/// Returns the total byte size of the USB descriptor tree for `device_handle`
/// (Syscall 533 / `0x215`).
///
/// # Safety
///
/// `handle` and `device_handle` must be valid USBD handles.
#[inline]
pub unsafe fn sys_usbd_get_descriptor_size(handle: u32, device_handle: u32) -> i32 {
    invoke!(SYS_USBD_GET_DESCRIPTOR_SIZE, handle, device_handle) as i32
}

/// Copies up to `desc_size` bytes of the USB descriptor tree for `device_handle`
/// into `descriptor` (Syscall 534 / `0x216`).
///
/// # Safety
///
/// `descriptor` must be writable for `desc_size` bytes.
#[inline]
pub unsafe fn sys_usbd_get_descriptor(
    handle: u32,
    device_handle: u32,
    descriptor: *mut c_void,
    desc_size: u32,
) -> i32 {
    invoke!(
        SYS_USBD_GET_DESCRIPTOR,
        handle,
        device_handle,
        descriptor,
        desc_size
    ) as i32
}

/// Registers a Logical Device Driver (LDD) named `s_product` of length `slen_product`
/// (Syscall 535 / `0x217`).
///
/// # Safety
///
/// `s_product` must be readable for `slen_product` bytes.
#[inline]
pub unsafe fn sys_usbd_register_ldd(
    handle: u32,
    s_product: *const u8,
    slen_product: u16,
) -> i32 {
    invoke!(SYS_USBD_REGISTER_LDD, handle, s_product, slen_product) as i32
}

/// Unregisters a previously registered Logical Device Driver (Syscall 536 / `0x218`).
///
/// # Safety
///
/// `s_product` must be readable for `slen_product` bytes.
#[inline]
pub unsafe fn sys_usbd_unregister_ldd(
    handle: u32,
    s_product: *const u8,
    slen_product: u16,
) -> i32 {
    invoke!(SYS_USBD_UNREGISTER_LDD, handle, s_product, slen_product) as i32
}

/// Opens a USB communication pipe on `device_handle` for `endpoint`
/// (Syscall 537 / `0x219`).
///
/// # Safety
///
/// `handle`, `device_handle`, and the endpoint parameters must satisfy LV2's
/// USBD pipe contract.
#[allow(clippy::too_many_arguments)]
#[inline]
pub unsafe fn sys_usbd_open_pipe(
    handle: u32,
    device_handle: u32,
    unk1: u32,
    unk2: u64,
    unk3: u64,
    endpoint: u32,
    attributes: u64,
) -> i32 {
    invoke!(
        SYS_USBD_OPEN_PIPE,
        handle,
        device_handle,
        unk1,
        unk2,
        unk3,
        endpoint,
        attributes
    ) as i32
}

/// Opens the default control pipe (endpoint 0) for `device_handle`
/// (Syscall 538 / `0x21A`).
///
/// # Safety
///
/// `handle` and `device_handle` must be valid USBD handles.
#[inline]
pub unsafe fn sys_usbd_open_default_pipe(handle: u32, device_handle: u32) -> i32 {
    invoke!(SYS_USBD_OPEN_DEFAULT_PIPE, handle, device_handle) as i32
}

/// Closes an open USB pipe (Syscall 539 / `0x21B`).
///
/// # Safety
///
/// `handle` and `pipe_handle` must be valid open USBD handles.
#[inline]
pub unsafe fn sys_usbd_close_pipe(handle: u32, pipe_handle: u32) -> i32 {
    invoke!(SYS_USBD_CLOSE_PIPE, handle, pipe_handle) as i32
}

/// Receives the next asynchronous USBD event into `arg1`, `arg2`, and `arg3`
/// (Syscall 540 / `0x21C`).
///
/// # Safety
///
/// `arg1`, `arg2`, and `arg3` must each be valid writable pointers to `u64`.
#[inline]
pub unsafe fn sys_usbd_receive_event(
    handle: u32,
    arg1: *mut u64,
    arg2: *mut u64,
    arg3: *mut u64,
) -> i32 {
    invoke!(SYS_USBD_RECEIVE_EVENT, handle, arg1, arg2, arg3) as i32
}

/// Polls/detects pending USB bus events (Syscall 541 / `0x21D`).
///
/// # Safety
///
/// The running firmware must implement `sys_usbd_detect_event`.
#[inline]
pub unsafe fn sys_usbd_detect_event() -> i32 {
    invoke!(SYS_USBD_DETECT_EVENT) as i32
}

/// Attaches a USB device to the calling LDD (Syscall 542 / `0x21E`).
///
/// # Safety
///
/// `handle` and `device_handle` must be valid USBD handles.
#[inline]
pub unsafe fn sys_usbd_attach(handle: u32, unk1: u32, unk2: u32, device_handle: u32) -> i32 {
    invoke!(SYS_USBD_ATTACH, handle, unk1, unk2, device_handle) as i32
}

/// Submits a control, bulk, or interrupt transfer on `id_pipe` (Syscall 543 / `0x21F`).
///
/// # Safety
///
/// When non-null, `buf` must be valid for `buf_size` bytes for the lifetime of
/// the transfer, and `request` must point to a valid [`UsbDeviceRequest`].
#[inline]
pub unsafe fn sys_usbd_transfer_data(
    handle: u32,
    id_pipe: u32,
    buf: *mut u8,
    buf_size: u32,
    request: *mut UsbDeviceRequest,
    type_transfer: u32,
) -> i32 {
    invoke!(
        SYS_USBD_TRANSFER_DATA,
        handle,
        id_pipe,
        buf,
        buf_size,
        request,
        type_transfer
    ) as i32
}

/// Submits an isochronous transfer on `id_pipe` (Syscall 544 / `0x220`).
///
/// # Safety
///
/// `iso_request` must point to a valid [`UsbDeviceIsoRequest`] whose `buf`
/// remains valid for the lifetime of the transfer.
#[inline]
pub unsafe fn sys_usbd_isochronous_transfer_data(
    handle: u32,
    id_pipe: u32,
    iso_request: *mut UsbDeviceIsoRequest,
) -> i32 {
    invoke!(
        SYS_USBD_ISOCHRONOUS_TRANSFER_DATA,
        handle,
        id_pipe,
        iso_request
    ) as i32
}

/// Queries the completion status and transferred byte count of a transfer
/// (Syscall 545 / `0x221`).
///
/// # Safety
///
/// When non-null, `result` and `count` must be valid writable pointers to `u32`.
#[inline]
pub unsafe fn sys_usbd_get_transfer_status(
    handle: u32,
    id_transfer: u32,
    unk1: u32,
    result: *mut u32,
    count: *mut u32,
) -> i32 {
    invoke!(
        SYS_USBD_GET_TRANSFER_STATUS,
        handle,
        id_transfer,
        unk1,
        result,
        count
    ) as i32
}

/// Queries the completion status of an isochronous transfer (Syscall 546 / `0x222`).
///
/// # Safety
///
/// When non-null, `request` and `result` must be valid writable pointers.
#[inline]
pub unsafe fn sys_usbd_get_isochronous_transfer_status(
    handle: u32,
    id_transfer: u32,
    unk1: u32,
    request: *mut UsbDeviceIsoRequest,
    result: *mut u32,
) -> i32 {
    invoke!(
        SYS_USBD_GET_ISOCHRONOUS_TRANSFER_STATUS,
        handle,
        id_transfer,
        unk1,
        request,
        result
    ) as i32
}

/// Queries the USB hub topology path for `device_handle` (Syscall 547 / `0x223`).
///
/// # Safety
///
/// `location` must be writable for the 16-byte LV2 device location buffer.
#[inline]
pub unsafe fn sys_usbd_get_device_location(
    handle: u32,
    device_handle: u32,
    location: *mut u8,
) -> i32 {
    invoke!(SYS_USBD_GET_DEVICE_LOCATION, handle, device_handle, location) as i32
}

/// Dispatches an internal USBD event (Syscall 548 / `0x224`, 2 parameters).
///
/// The exact parameter semantics are not publicly documented; raw 64-bit
/// register values are passed directly.
///
/// # Safety
///
/// The caller must satisfy the LV2 kernel contract for `sys_usbd_send_event`.
#[inline]
pub unsafe fn sys_usbd_send_event(arg0: u64, arg1: u64) -> i32 {
    invoke!(SYS_USBD_SEND_EVENT, arg0, arg1) as i32
}

/// Sends a message on a USBD event port (Syscall 549 / `0x225`).
///
/// # Safety
///
/// `handle` must be a valid USBD handle.
#[inline]
pub unsafe fn sys_usbd_event_port_send(handle: u32, arg1: u64, arg2: u64, arg3: u64) -> i32 {
    invoke!(SYS_USBD_EVENT_PORT_SEND, handle, arg1, arg2, arg3) as i32
}

/// Allocates USBD DMA/transfer memory (Syscall 550 / `0x226`, 3 parameters).
///
/// The exact parameter semantics are not publicly documented; raw 64-bit
/// register values are passed directly.
///
/// # Safety
///
/// The caller must satisfy the LV2 kernel contract for `sys_usbd_allocate_memory`.
#[inline]
pub unsafe fn sys_usbd_allocate_memory(arg0: u64, arg1: u64, arg2: u64) -> i32 {
    invoke!(SYS_USBD_ALLOCATE_MEMORY, arg0, arg1, arg2) as i32
}

/// Frees USBD DMA/transfer memory (Syscall 551 / `0x227`, 2 parameters).
///
/// The exact parameter semantics are not publicly documented; raw 64-bit
/// register values are passed directly.
///
/// # Safety
///
/// The caller must satisfy the LV2 kernel contract for `sys_usbd_free_memory`.
#[inline]
pub unsafe fn sys_usbd_free_memory(arg0: u64, arg1: u64) -> i32 {
    invoke!(SYS_USBD_FREE_MEMORY, arg0, arg1) as i32
}

/// Writes the bus speed of `device_handle` into `speed` (Syscall 556 / `0x22C`).
///
/// # Safety
///
/// `speed` must be a valid writable pointer to a `u8`.
#[inline]
pub unsafe fn sys_usbd_get_device_speed(
    handle: u32,
    device_handle: u32,
    speed: *mut u8,
) -> i32 {
    invoke!(SYS_USBD_GET_DEVICE_SPEED, handle, device_handle, speed) as i32
}

/// Unregisters an extra Logical Device Driver (Syscall 558 / `0x22E`).
///
/// # Safety
///
/// `s_product` must be readable for `slen_product` bytes.
#[inline]
pub unsafe fn sys_usbd_unregister_extra_ldd(
    handle: u32,
    s_product: *const u8,
    slen_product: u16,
) -> i32 {
    invoke!(SYS_USBD_UNREGISTER_EXTRA_LDD, handle, s_product, slen_product) as i32
}

/// Registers an extra Logical Device Driver matching `id_vendor` and product
/// IDs in `id_product_min..=id_product_max` (Syscall 559 / `0x22F`).
///
/// # Safety
///
/// `s_product` must be readable for `slen_product` bytes.
#[inline]
pub unsafe fn sys_usbd_register_extra_ldd(
    handle: u32,
    s_product: *const u8,
    slen_product: u16,
    id_vendor: u16,
    id_product_min: u16,
    id_product_max: u16,
) -> i32 {
    invoke!(
        SYS_USBD_REGISTER_EXTRA_LDD,
        handle,
        s_product,
        slen_product,
        id_vendor,
        id_product_min,
        id_product_max
    ) as i32
}
