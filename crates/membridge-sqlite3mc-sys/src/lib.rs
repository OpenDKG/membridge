//! Raw FFI for the SQLite3 Multiple Ciphers amalgamation.
//!
//! This crate deliberately exposes only the C surface membridge uses. Keeping
//! the bindings small makes the encrypted-store spike auditable and avoids a
//! bindgen/libclang dependency on Windows CI.

#![allow(non_camel_case_types)]

use std::ffi::{CStr, c_char, c_int, c_void};
use std::ptr;

pub type sqlite3_int64 = i64;
pub type sqlite3_destructor_type = Option<unsafe extern "C" fn(*mut c_void)>;

pub enum sqlite3 {}
pub enum sqlite3_stmt {}

pub const SQLITE_OK: c_int = 0;
pub const SQLITE_ROW: c_int = 100;
pub const SQLITE_DONE: c_int = 101;

pub const SQLITE_OPEN_READONLY: c_int = 0x0000_0001;
pub const SQLITE_OPEN_READWRITE: c_int = 0x0000_0002;
pub const SQLITE_OPEN_CREATE: c_int = 0x0000_0004;
pub const SQLITE_OPEN_URI: c_int = 0x0000_0040;
pub const SQLITE_OPEN_FULLMUTEX: c_int = 0x0001_0000;

pub const SQLITE_INTEGER: c_int = 1;
pub const SQLITE_FLOAT: c_int = 2;
pub const SQLITE_TEXT: c_int = 3;
pub const SQLITE_BLOB: c_int = 4;
pub const SQLITE_NULL: c_int = 5;

pub type ExecCallback = Option<
    unsafe extern "C" fn(
        arg: *mut c_void,
        columns: c_int,
        values: *mut *mut c_char,
        names: *mut *mut c_char,
    ) -> c_int,
>;

unsafe extern "C" {
    pub fn sqlite3_libversion() -> *const c_char;
    pub fn sqlite3_sourceid() -> *const c_char;
    pub fn sqlite3_open_v2(
        filename: *const c_char,
        db: *mut *mut sqlite3,
        flags: c_int,
        vfs: *const c_char,
    ) -> c_int;
    pub fn sqlite3_close_v2(db: *mut sqlite3) -> c_int;
    pub fn sqlite3_errmsg(db: *mut sqlite3) -> *const c_char;
    pub fn sqlite3_errcode(db: *mut sqlite3) -> c_int;
    pub fn sqlite3_extended_result_codes(db: *mut sqlite3, enabled: c_int) -> c_int;
    pub fn sqlite3_busy_timeout(db: *mut sqlite3, milliseconds: c_int) -> c_int;
    pub fn sqlite3_exec(
        db: *mut sqlite3,
        sql: *const c_char,
        callback: ExecCallback,
        arg: *mut c_void,
        errmsg: *mut *mut c_char,
    ) -> c_int;
    pub fn sqlite3_free(ptr: *mut c_void);
    pub fn sqlite3_prepare_v2(
        db: *mut sqlite3,
        sql: *const c_char,
        bytes: c_int,
        stmt: *mut *mut sqlite3_stmt,
        tail: *mut *const c_char,
    ) -> c_int;
    pub fn sqlite3_finalize(stmt: *mut sqlite3_stmt) -> c_int;
    pub fn sqlite3_step(stmt: *mut sqlite3_stmt) -> c_int;
    pub fn sqlite3_reset(stmt: *mut sqlite3_stmt) -> c_int;
    pub fn sqlite3_clear_bindings(stmt: *mut sqlite3_stmt) -> c_int;
    pub fn sqlite3_bind_null(stmt: *mut sqlite3_stmt, index: c_int) -> c_int;
    pub fn sqlite3_bind_int64(stmt: *mut sqlite3_stmt, index: c_int, value: sqlite3_int64)
    -> c_int;
    pub fn sqlite3_bind_text(
        stmt: *mut sqlite3_stmt,
        index: c_int,
        value: *const c_char,
        bytes: c_int,
        destructor: sqlite3_destructor_type,
    ) -> c_int;
    pub fn sqlite3_bind_blob(
        stmt: *mut sqlite3_stmt,
        index: c_int,
        value: *const c_void,
        bytes: c_int,
        destructor: sqlite3_destructor_type,
    ) -> c_int;
    pub fn sqlite3_changes(db: *mut sqlite3) -> c_int;
    pub fn sqlite3_column_count(stmt: *mut sqlite3_stmt) -> c_int;
    pub fn sqlite3_bind_parameter_count(stmt: *mut sqlite3_stmt) -> c_int;
    pub fn sqlite3_column_type(stmt: *mut sqlite3_stmt, column: c_int) -> c_int;
    pub fn sqlite3_column_int64(stmt: *mut sqlite3_stmt, column: c_int) -> sqlite3_int64;
    pub fn sqlite3_column_text(stmt: *mut sqlite3_stmt, column: c_int) -> *const u8;
    pub fn sqlite3_column_blob(stmt: *mut sqlite3_stmt, column: c_int) -> *const c_void;
    pub fn sqlite3_column_bytes(stmt: *mut sqlite3_stmt, column: c_int) -> c_int;

    // SQLCipher-compatible keying API implemented by SQLite3 Multiple Ciphers.
    // The key must be supplied before any other statement touches the database.
    pub fn sqlite3_key(db: *mut sqlite3, key: *const c_void, key_bytes: c_int) -> c_int;
    pub fn sqlite3_rekey(db: *mut sqlite3, key: *const c_void, key_bytes: c_int) -> c_int;
}

/// SQLite's `SQLITE_TRANSIENT` sentinel: copy the bound value immediately.
///
/// This cannot be a `const` because a function pointer cannot be created from
/// an integer in const evaluation.
pub fn transient() -> sqlite3_destructor_type {
    Some(unsafe { std::mem::transmute::<isize, unsafe extern "C" fn(*mut c_void)>(-1) })
}

/// SQLite library version reported by the compiled amalgamation.
pub fn libversion() -> String {
    unsafe {
        let ptr = sqlite3_libversion();
        if ptr.is_null() {
            return "unknown".to_owned();
        }
        CStr::from_ptr(ptr).to_string_lossy().into_owned()
    }
}

/// Source identifier reported by the compiled amalgamation.
pub fn sourceid() -> String {
    unsafe {
        let ptr = sqlite3_sourceid();
        if ptr.is_null() {
            return "unknown".to_owned();
        }
        CStr::from_ptr(ptr).to_string_lossy().into_owned()
    }
}

/// Convenience for callers that need the canonical null pointer.
pub fn null_ptr<T>() -> *mut T {
    ptr::null_mut()
}
