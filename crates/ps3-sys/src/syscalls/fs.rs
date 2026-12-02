//! Direct CellOS LV2 filesystem syscalls (`sys_fs_*`, selectors 801–832).
//!
//! These are raw LV2 kernel traps that do not require `cellFs` / `libfs.sprx`
//! dynamic imports.

use core::ffi::c_void;

const SYS_FS_OPEN: u64 = 801;
const SYS_FS_READ: u64 = 802;
const SYS_FS_WRITE: u64 = 803;
const SYS_FS_CLOSE: u64 = 804;
const SYS_FS_OPENDIR: u64 = 805;
const SYS_FS_READDIR: u64 = 806;
const SYS_FS_CLOSEDIR: u64 = 807;
const SYS_FS_STAT: u64 = 808;
const SYS_FS_FSTAT: u64 = 809;
const SYS_FS_MKDIR: u64 = 811;
const SYS_FS_RENAME: u64 = 812;
const SYS_FS_RMDIR: u64 = 813;
const SYS_FS_UNLINK: u64 = 814;
const SYS_FS_UTIME: u64 = 815;
const SYS_FS_LSEEK: u64 = 818;
const SYS_FS_FSYNC: u64 = 820;
const SYS_FS_TRUNCATE: u64 = 831;
const SYS_FS_FTRUNCATE: u64 = 832;
const SYS_FS_CHMOD: u64 = 834;

pub const CELL_FS_O_RDONLY: i32 = 0o000_000;
pub const CELL_FS_O_WRONLY: i32 = 0o000_001;
pub const CELL_FS_O_RDWR: i32 = 0o000_002;
pub const CELL_FS_O_ACCMODE: i32 = 0o000_003;
pub const CELL_FS_O_CREAT: i32 = 0o000_100;
pub const CELL_FS_O_EXCL: i32 = 0o000_200;
pub const CELL_FS_O_TRUNC: i32 = 0o001_000;
pub const CELL_FS_O_APPEND: i32 = 0o002_000;

pub const CELL_FS_SEEK_SET: i32 = 0;
pub const CELL_FS_SEEK_CUR: i32 = 1;
pub const CELL_FS_SEEK_END: i32 = 2;

pub const CELL_FS_S_IFMT: u32 = 0o170_000;
pub const CELL_FS_S_IFDIR: u32 = 0o040_000;
pub const CELL_FS_S_IFREG: u32 = 0o100_000;
pub const CELL_FS_S_IFLNK: u32 = 0o120_000;

pub const CELL_FS_TYPE_UNKNOWN: u8 = 0;
pub const CELL_FS_TYPE_DIRECTORY: u8 = 1;
pub const CELL_FS_TYPE_REGULAR: u8 = 2;
pub const CELL_FS_TYPE_SYMLINK: u8 = 3;

#[repr(C, packed(4))]
#[derive(Clone, Copy, Default)]
pub struct CellFsStat {
    pub st_mode: u32,
    pub st_uid: i32,
    pub st_gid: i32,
    pub st_atime: i64,
    pub st_mtime: i64,
    pub st_ctime: i64,
    pub st_size: u64,
    pub st_blksize: u64,
}

impl core::fmt::Debug for CellFsStat {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("CellFsStat")
            .field("st_mode", &{ self.st_mode })
            .field("st_uid", &{ self.st_uid })
            .field("st_gid", &{ self.st_gid })
            .field("st_atime", &{ self.st_atime })
            .field("st_mtime", &{ self.st_mtime })
            .field("st_ctime", &{ self.st_ctime })
            .field("st_size", &{ self.st_size })
            .field("st_blksize", &{ self.st_blksize })
            .finish()
    }
}

assert_layout!(
    CellFsStat,
    52,
    4,
    st_mode = 0,
    st_uid = 4,
    st_gid = 8,
    st_atime = 12,
    st_mtime = 20,
    st_ctime = 28,
    st_size = 36,
    st_blksize = 44,
);

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct CellFsDirent {
    pub d_type: u8,
    pub d_namlen: u8,
    pub d_name: [u8; 256],
}

impl Default for CellFsDirent {
    fn default() -> Self {
        Self {
            d_type: 0,
            d_namlen: 0,
            d_name: [0; 256],
        }
    }
}

assert_layout!(CellFsDirent, 258, 1, d_type = 0, d_namlen = 1, d_name = 2);

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct CellFsUtimbuf {
    pub actime: i64,
    pub modtime: i64,
}

assert_layout!(CellFsUtimbuf, 16, 8, actime = 0, modtime = 8);

/// Opens a file at `path` (NUL-terminated) and writes its descriptor to `fd`.
///
/// # Safety
///
/// `path` must be a valid NUL-terminated C string, `fd` must be writable, and
/// `arg` must be valid for `size` bytes when non-null.
#[inline]
pub unsafe fn sys_fs_open(
    path: *const u8,
    flags: i32,
    fd: *mut i32,
    mode: i32,
    arg: *const c_void,
    size: u64,
) -> i32 {
    invoke!(SYS_FS_OPEN, path, flags, fd, mode, arg, size) as i32
}

/// Reads up to `nbytes` from `fd` into `buf`.
///
/// # Safety
///
/// `buf` must be writable for `nbytes` bytes and `nread` must be writable.
#[inline]
pub unsafe fn sys_fs_read(fd: i32, buf: *mut c_void, nbytes: u64, nread: *mut u64) -> i32 {
    invoke!(SYS_FS_READ, fd, buf, nbytes, nread) as i32
}

/// Writes up to `nbytes` from `buf` to `fd`.
///
/// # Safety
///
/// `buf` must be readable for `nbytes` bytes and `nwrite` must be writable.
#[inline]
pub unsafe fn sys_fs_write(fd: i32, buf: *const c_void, nbytes: u64, nwrite: *mut u64) -> i32 {
    invoke!(SYS_FS_WRITE, fd, buf, nbytes, nwrite) as i32
}

/// Closes an open file descriptor.
///
/// # Safety
///
/// `fd` must be a valid open LV2 file descriptor owned by the caller.
#[inline]
pub unsafe fn sys_fs_close(fd: i32) -> i32 {
    invoke!(SYS_FS_CLOSE, fd) as i32
}

/// Opens a directory for iteration.
///
/// # Safety
///
/// `path` must be a valid NUL-terminated C string and `fd` must be writable.
#[inline]
pub unsafe fn sys_fs_opendir(path: *const u8, fd: *mut i32) -> i32 {
    invoke!(SYS_FS_OPENDIR, path, fd) as i32
}

/// Reads the next directory entry into `dir`. `nread` is set to 0 at end of directory.
///
/// # Safety
///
/// `dir` and `nread` must be writable.
#[inline]
pub unsafe fn sys_fs_readdir(fd: i32, dir: *mut CellFsDirent, nread: *mut u64) -> i32 {
    invoke!(SYS_FS_READDIR, fd, dir, nread) as i32
}

/// Closes a directory descriptor.
///
/// # Safety
///
/// `fd` must be a valid open LV2 directory descriptor owned by the caller.
#[inline]
pub unsafe fn sys_fs_closedir(fd: i32) -> i32 {
    invoke!(SYS_FS_CLOSEDIR, fd) as i32
}

/// Queries metadata for `path`.
///
/// # Safety
///
/// `path` must be a valid NUL-terminated C string and `sb` must be writable.
#[inline]
pub unsafe fn sys_fs_stat(path: *const u8, sb: *mut CellFsStat) -> i32 {
    invoke!(SYS_FS_STAT, path, sb) as i32
}

/// Queries metadata for open file descriptor `fd`.
///
/// # Safety
///
/// `sb` must be writable.
#[inline]
pub unsafe fn sys_fs_fstat(fd: i32, sb: *mut CellFsStat) -> i32 {
    invoke!(SYS_FS_FSTAT, fd, sb) as i32
}

/// Creates a directory at `path` with `mode`.
///
/// # Safety
///
/// `path` must be a valid NUL-terminated C string.
#[inline]
pub unsafe fn sys_fs_mkdir(path: *const u8, mode: i32) -> i32 {
    invoke!(SYS_FS_MKDIR, path, mode) as i32
}

/// Renames `from` to `to`.
///
/// # Safety
///
/// `from` and `to` must be valid NUL-terminated C strings.
#[inline]
pub unsafe fn sys_fs_rename(from: *const u8, to: *const u8) -> i32 {
    invoke!(SYS_FS_RENAME, from, to) as i32
}

/// Removes an empty directory at `path`.
///
/// # Safety
///
/// `path` must be a valid NUL-terminated C string.
#[inline]
pub unsafe fn sys_fs_rmdir(path: *const u8) -> i32 {
    invoke!(SYS_FS_RMDIR, path) as i32
}

/// Removes a file at `path`.
///
/// # Safety
///
/// `path` must be a valid NUL-terminated C string.
#[inline]
pub unsafe fn sys_fs_unlink(path: *const u8) -> i32 {
    invoke!(SYS_FS_UNLINK, path) as i32
}

/// Repositions the file offset for `fd` and writes the new position to `pos`.
///
/// # Safety
///
/// `pos` must be writable.
#[inline]
pub unsafe fn sys_fs_lseek(fd: i32, offset: i64, whence: i32, pos: *mut u64) -> i32 {
    invoke!(SYS_FS_LSEEK, fd, offset, whence, pos) as i32
}

/// Flushes buffered data for `fd` to storage.
///
/// # Safety
///
/// `fd` must be a valid open LV2 file descriptor.
#[inline]
pub unsafe fn sys_fs_fsync(fd: i32) -> i32 {
    invoke!(SYS_FS_FSYNC, fd) as i32
}

/// Truncates the file at `path` to `size` bytes.
///
/// # Safety
///
/// `path` must be a valid NUL-terminated C string.
#[inline]
pub unsafe fn sys_fs_truncate(path: *const u8, size: u64) -> i32 {
    invoke!(SYS_FS_TRUNCATE, path, size) as i32
}

/// Truncates the open file `fd` to `size` bytes.
///
/// # Safety
///
/// `fd` must be a valid open LV2 file descriptor.
#[inline]
pub unsafe fn sys_fs_ftruncate(fd: i32, size: u64) -> i32 {
    invoke!(SYS_FS_FTRUNCATE, fd, size) as i32
}

/// Changes file mode bits at `path`.
///
/// # Safety
///
/// `path` must be a valid NUL-terminated C string.
#[inline]
pub unsafe fn sys_fs_chmod(path: *const u8, mode: i32) -> i32 {
    invoke!(SYS_FS_CHMOD, path, mode) as i32
}

/// Updates access and modification timestamps for `path`.
///
/// # Safety
///
/// `path` must be a valid NUL-terminated C string and `timep` must be readable
/// (or null to set both timestamps to the current time).
#[inline]
pub unsafe fn sys_fs_utime(path: *const u8, timep: *const CellFsUtimbuf) -> i32 {
    invoke!(SYS_FS_UTIME, path, timep) as i32
}
