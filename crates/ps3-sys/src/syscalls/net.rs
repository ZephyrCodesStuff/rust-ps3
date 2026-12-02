//! Direct CellOS LV2 BSD networking syscalls (`sys_net_bnet_*`, selectors 700–716).
//!
//! These syscalls return a non-negative value on success or a negated
//! `SYS_NET_E*` BSD errno on failure.

use core::ffi::c_void;

const SYS_NET_BNET_ACCEPT: u64 = 700;
const SYS_NET_BNET_BIND: u64 = 701;
const SYS_NET_BNET_CONNECT: u64 = 702;
const SYS_NET_BNET_GETPEERNAME: u64 = 703;
const SYS_NET_BNET_GETSOCKNAME: u64 = 704;
const SYS_NET_BNET_GETSOCKOPT: u64 = 705;
const SYS_NET_BNET_LISTEN: u64 = 706;
const SYS_NET_BNET_RECVFROM: u64 = 707;
const SYS_NET_BNET_SENDTO: u64 = 710;
const SYS_NET_BNET_SETSOCKOPT: u64 = 711;
const SYS_NET_BNET_SHUTDOWN: u64 = 712;
const SYS_NET_BNET_SOCKET: u64 = 713;
const SYS_NET_BNET_CLOSE: u64 = 714;
const SYS_NET_BNET_POLL: u64 = 715;

pub const AF_INET: i32 = 2;
pub const SOCK_STREAM: i32 = 1;
pub const SOCK_DGRAM: i32 = 2;
pub const SOCK_RAW: i32 = 3;

pub const IPPROTO_IP: i32 = 0;
pub const IPPROTO_TCP: i32 = 6;
pub const IPPROTO_UDP: i32 = 17;

pub const SHUT_RD: i32 = 0;
pub const SHUT_WR: i32 = 1;
pub const SHUT_RDWR: i32 = 2;

pub const MSG_PEEK: i32 = 0x2;
pub const MSG_DONTWAIT: i32 = 0x80;

pub const SOL_SOCKET: i32 = 0xffff;
pub const SO_REUSEADDR: i32 = 0x0004;
pub const SO_KEEPALIVE: i32 = 0x0008;
pub const SO_BROADCAST: i32 = 0x0020;
pub const SO_LINGER: i32 = 0x0080;
pub const SO_SNDTIMEO: i32 = 0x1005;
pub const SO_RCVTIMEO: i32 = 0x1006;
pub const SO_ERROR: i32 = 0x1007;
pub const SO_NBIO: i32 = 0x1100;

pub const IP_TTL: i32 = 4;
pub const IP_MULTICAST_TTL: i32 = 10;
pub const IP_MULTICAST_LOOP: i32 = 11;
pub const IP_ADD_MEMBERSHIP: i32 = 12;
pub const IP_DROP_MEMBERSHIP: i32 = 13;

pub const TCP_NODELAY: i32 = 1;

pub const POLLIN: i16 = 0x0001;
pub const POLLOUT: i16 = 0x0004;
pub const POLLERR: i16 = 0x0008;
pub const POLLHUP: i16 = 0x0010;
pub const POLLNVAL: i16 = 0x0020;

// CellOS `sys_net` BSD errno codes (returned negated by `sys_net_bnet_*`).
pub const SYS_NET_EPERM: i32 = 1;
pub const SYS_NET_ENOENT: i32 = 2;
pub const SYS_NET_EINTR: i32 = 4;
pub const SYS_NET_EIO: i32 = 5;
pub const SYS_NET_EBADF: i32 = 9;
pub const SYS_NET_ENOMEM: i32 = 12;
pub const SYS_NET_EACCES: i32 = 13;
pub const SYS_NET_EFAULT: i32 = 14;
pub const SYS_NET_EBUSY: i32 = 16;
pub const SYS_NET_EINVAL: i32 = 22;
pub const SYS_NET_EMFILE: i32 = 24;
pub const SYS_NET_EPIPE: i32 = 32;
pub const SYS_NET_EAGAIN: i32 = 35;
pub const SYS_NET_EWOULDBLOCK: i32 = SYS_NET_EAGAIN;
pub const SYS_NET_EINPROGRESS: i32 = 36;
pub const SYS_NET_EALREADY: i32 = 37;
pub const SYS_NET_ENOTSOCK: i32 = 38;
pub const SYS_NET_EMSGSIZE: i32 = 40;
pub const SYS_NET_ENOPROTOOPT: i32 = 42;
pub const SYS_NET_EOPNOTSUPP: i32 = 45;
pub const SYS_NET_EAFNOSUPPORT: i32 = 47;
pub const SYS_NET_EADDRINUSE: i32 = 48;
pub const SYS_NET_EADDRNOTAVAIL: i32 = 49;
pub const SYS_NET_ENETDOWN: i32 = 50;
pub const SYS_NET_ENETUNREACH: i32 = 51;
pub const SYS_NET_ECONNABORTED: i32 = 53;
pub const SYS_NET_ECONNRESET: i32 = 54;
pub const SYS_NET_EISCONN: i32 = 56;
pub const SYS_NET_ENOTCONN: i32 = 57;
pub const SYS_NET_ETIMEDOUT: i32 = 60;
pub const SYS_NET_ECONNREFUSED: i32 = 61;
pub const SYS_NET_EHOSTDOWN: i32 = 64;
pub const SYS_NET_EHOSTUNREACH: i32 = 65;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct SockAddrIn {
    pub sin_len: u8,
    pub sin_family: u8,
    pub sin_port: u16,
    pub sin_addr: u32,
    pub sin_zero: [u8; 8],
}

assert_layout!(
    SockAddrIn,
    16,
    4,
    sin_len = 0,
    sin_family = 1,
    sin_port = 2,
    sin_addr = 4,
    sin_zero = 8,
);

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Timeval {
    pub tv_sec: i64,
    pub tv_usec: i64,
}

assert_layout!(Timeval, 16, 8, tv_sec = 0, tv_usec = 8);

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Linger {
    pub l_onoff: i32,
    pub l_linger: i32,
}

assert_layout!(Linger, 8, 4, l_onoff = 0, l_linger = 4);

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct IpMreq {
    pub imr_multiaddr: u32,
    pub imr_interface: u32,
}

assert_layout!(IpMreq, 8, 4, imr_multiaddr = 0, imr_interface = 4);

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PollFd {
    pub fd: i32,
    pub events: i16,
    pub revents: i16,
}

assert_layout!(PollFd, 8, 4, fd = 0, events = 4, revents = 6);

/// Creates a socket descriptor.
///
/// # Safety
///
/// The caller must close any returned non-negative descriptor with [`sys_net_bnet_close`].
#[inline]
pub unsafe fn sys_net_bnet_socket(family: i32, ty: i32, protocol: i32) -> i32 {
    invoke!(SYS_NET_BNET_SOCKET, family, ty, protocol) as i32
}

/// Closes a socket descriptor.
///
/// # Safety
///
/// `fd` must be a valid open socket descriptor owned by the caller.
#[inline]
pub unsafe fn sys_net_bnet_close(fd: i32) -> i32 {
    invoke!(SYS_NET_BNET_CLOSE, fd) as i32
}

/// Binds a socket to a local address.
///
/// # Safety
///
/// `addr` must be readable for `addrlen` bytes.
#[inline]
pub unsafe fn sys_net_bnet_bind(s: i32, addr: *const c_void, addrlen: u32) -> i32 {
    invoke!(SYS_NET_BNET_BIND, s, addr, addrlen) as i32
}

/// Marks a socket as passive for incoming connections.
///
/// # Safety
///
/// `s` must be a valid bound stream socket descriptor.
#[inline]
pub unsafe fn sys_net_bnet_listen(s: i32, backlog: i32) -> i32 {
    invoke!(SYS_NET_BNET_LISTEN, s, backlog) as i32
}

/// Accepts a pending connection on a listening socket.
///
/// # Safety
///
/// When non-null, `addr` and `paddrlen` must be valid writable buffers.
#[inline]
pub unsafe fn sys_net_bnet_accept(s: i32, addr: *mut c_void, paddrlen: *mut u32) -> i32 {
    invoke!(SYS_NET_BNET_ACCEPT, s, addr, paddrlen) as i32
}

/// Initiates a connection on a socket.
///
/// # Safety
///
/// `addr` must be readable for `addrlen` bytes.
#[inline]
pub unsafe fn sys_net_bnet_connect(s: i32, addr: *const c_void, addrlen: u32) -> i32 {
    invoke!(SYS_NET_BNET_CONNECT, s, addr, addrlen) as i32
}

/// Queries the remote peer address of a connected socket.
///
/// # Safety
///
/// `addr` must be writable for `*paddrlen` bytes and `paddrlen` must be readable/writable.
#[inline]
pub unsafe fn sys_net_bnet_getpeername(s: i32, addr: *mut c_void, paddrlen: *mut u32) -> i32 {
    invoke!(SYS_NET_BNET_GETPEERNAME, s, addr, paddrlen) as i32
}

/// Queries the local address bound to a socket.
///
/// # Safety
///
/// `addr` must be writable for `*paddrlen` bytes and `paddrlen` must be readable/writable.
#[inline]
pub unsafe fn sys_net_bnet_getsockname(s: i32, addr: *mut c_void, paddrlen: *mut u32) -> i32 {
    invoke!(SYS_NET_BNET_GETSOCKNAME, s, addr, paddrlen) as i32
}

/// Reads a socket option value.
///
/// # Safety
///
/// `optval` must be writable for `*optlen` bytes and `optlen` must be readable/writable.
#[inline]
pub unsafe fn sys_net_bnet_getsockopt(
    s: i32,
    level: i32,
    optname: i32,
    optval: *mut c_void,
    optlen: *mut u32,
) -> i32 {
    invoke!(SYS_NET_BNET_GETSOCKOPT, s, level, optname, optval, optlen) as i32
}

/// Sets a socket option value.
///
/// # Safety
///
/// `optval` must be readable for `optlen` bytes.
#[inline]
pub unsafe fn sys_net_bnet_setsockopt(
    s: i32,
    level: i32,
    optname: i32,
    optval: *const c_void,
    optlen: u32,
) -> i32 {
    invoke!(SYS_NET_BNET_SETSOCKOPT, s, level, optname, optval, optlen) as i32
}

/// Receives bytes from a socket, optionally writing the sender's address.
///
/// # Safety
///
/// `buf` must be writable for `len` bytes. When non-null, `addr` and `paddrlen` must be valid.
#[inline]
pub unsafe fn sys_net_bnet_recvfrom(
    s: i32,
    buf: *mut c_void,
    len: usize,
    flags: i32,
    addr: *mut c_void,
    paddrlen: *mut u32,
) -> i32 {
    invoke!(SYS_NET_BNET_RECVFROM, s, buf, len, flags, addr, paddrlen) as i32
}

/// Sends bytes on a socket, optionally targeting `addr`.
///
/// # Safety
///
/// `buf` must be readable for `len` bytes. When non-null, `addr` must be readable for `addrlen` bytes.
#[inline]
pub unsafe fn sys_net_bnet_sendto(
    s: i32,
    buf: *const c_void,
    len: usize,
    flags: i32,
    addr: *const c_void,
    addrlen: u32,
) -> i32 {
    invoke!(SYS_NET_BNET_SENDTO, s, buf, len, flags, addr, addrlen) as i32
}

/// Shuts down part or all of a full-duplex connection.
///
/// # Safety
///
/// `s` must be a valid open socket descriptor.
#[inline]
pub unsafe fn sys_net_bnet_shutdown(s: i32, how: i32) -> i32 {
    invoke!(SYS_NET_BNET_SHUTDOWN, s, how) as i32
}

/// Polls an array of socket descriptors for readiness events.
///
/// # Safety
///
/// `fds` must be valid for reads/writes of `nfds` [`PollFd`] entries.
#[inline]
pub unsafe fn sys_net_bnet_poll(fds: *mut PollFd, nfds: i32, timeout_ms: i32) -> i32 {
    invoke!(SYS_NET_BNET_POLL, fds, nfds, timeout_ms) as i32
}
