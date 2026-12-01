//! Minimal encrypted SQLite store used by the Gate 0.2 spike.
//!
//! This is intentionally not the final Phase 1 schema layer. It proves the
//! Windows build, keying order, WAL mode, FTS5 availability, and the query
//! escaping boundary against the real SQLite3 Multiple Ciphers amalgamation.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::ptr;

use membridge_sqlite3mc_sys as ffi;
use thiserror::Error;

/// A single result cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cell {
    Null,
    Integer(i64),
    Real(String),
    Text(String),
    Blob(Vec<u8>),
}

impl Cell {
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Integer(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Text(value) => Some(value),
            _ => None,
        }
    }
}

/// A bound SQL value.
#[derive(Debug, Clone, Copy)]
pub enum Value<'a> {
    Null,
    Integer(i64),
    Text(&'a str),
    Blob(&'a [u8]),
}

/// Errors from the encrypted store.
#[derive(Debug, Error)]
pub enum StoreError {
    #[error("sqlite error {code}: {message}")]
    Sqlite { code: c_int, message: String },

    #[error("sqlite returned no rows")]
    NoRows,

    #[error("sqlite parameter count mismatch: expected {expected}, got {actual}")]
    ParameterCount { expected: usize, actual: usize },

    #[error("value is too large for sqlite: {0}")]
    TooLarge(&'static str),

    #[error("string contains an interior NUL byte")]
    InteriorNul(#[from] std::ffi::NulError),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

/// Encrypted SQLite connection.
pub struct Store {
    db: *mut ffi::sqlite3,
    path: PathBuf,
}

impl Store {
    /// Open a database and immediately apply the raw 256-bit key.
    ///
    /// `sqlite3_key` must run before any statement reads the database header,
    /// so the key is applied before the first verification query.
    pub fn open_encrypted(path: impl AsRef<Path>, key: &[u8]) -> Result<Self, StoreError> {
        if key.is_empty() {
            return Err(StoreError::TooLarge("encryption key must not be empty"));
        }
        if key.len() > c_int::MAX as usize {
            return Err(StoreError::TooLarge("encryption key"));
        }

        let path = path.as_ref().to_path_buf();
        let c_path = CString::new(path.to_string_lossy().as_bytes())?;
        let mut db = ptr::null_mut();

        let flags =
            ffi::SQLITE_OPEN_READWRITE | ffi::SQLITE_OPEN_CREATE | ffi::SQLITE_OPEN_FULLMUTEX;
        let rc = unsafe { ffi::sqlite3_open_v2(c_path.as_ptr(), &mut db, flags, ptr::null()) };

        if rc != ffi::SQLITE_OK {
            let message = if db.is_null() {
                format!("sqlite3_open_v2 failed with code {rc}")
            } else {
                unsafe { errmsg(db) }
            };
            if !db.is_null() {
                unsafe {
                    ffi::sqlite3_close_v2(db);
                }
            }
            return Err(StoreError::Sqlite { code: rc, message });
        }

        let store = Self { db, path };

        let rc = unsafe { ffi::sqlite3_extended_result_codes(store.db, 1) };
        store.ensure(rc)?;

        let rc = unsafe { ffi::sqlite3_busy_timeout(store.db, 5_000) };
        store.ensure(rc)?;

        let rc = unsafe {
            ffi::sqlite3_key(store.db, key.as_ptr().cast::<c_void>(), key.len() as c_int)
        };
        store.ensure(rc)?;

        // Force a header read now. A wrong key fails here rather than later in
        // the middle of an unrelated operation.
        store.query_i64("SELECT count(*) FROM sqlite_master", &[])?;

        Ok(store)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Execute one or more statements without parameters.
    pub fn exec_batch(&self, sql: &str) -> Result<(), StoreError> {
        let c_sql = CString::new(sql)?;
        let mut error_message: *mut c_char = ptr::null_mut();
        let rc = unsafe {
            ffi::sqlite3_exec(
                self.db,
                c_sql.as_ptr(),
                None,
                ptr::null_mut(),
                &mut error_message,
            )
        };

        if rc == ffi::SQLITE_OK {
            Ok(())
        } else {
            let message = if error_message.is_null() {
                unsafe { errmsg(self.db) }
            } else {
                let message = unsafe { CStr::from_ptr(error_message) }
                    .to_string_lossy()
                    .into_owned();
                unsafe {
                    ffi::sqlite3_free(error_message.cast::<c_void>());
                }
                message
            };
            Err(StoreError::Sqlite { code: rc, message })
        }
    }

    /// Execute one parameterized statement and return the changed-row count.
    pub fn execute(&self, sql: &str, params: &[Value<'_>]) -> Result<usize, StoreError> {
        let mut statement = Statement::prepare(self.db, sql)?;
        statement.bind(params)?;

        loop {
            match statement.step()? {
                ffi::SQLITE_DONE => break,
                ffi::SQLITE_ROW => continue,
                code => {
                    return Err(StoreError::Sqlite {
                        code,
                        message: unsafe { errmsg(self.db) },
                    });
                }
            }
        }

        let changes = unsafe { ffi::sqlite3_changes(self.db) }.max(0) as usize;
        statement.finish()?;
        Ok(changes)
    }

    /// Run `BEGIN IMMEDIATE`, the closure, then `COMMIT`; roll back on error.
    ///
    /// The store is serialized behind the daemon's mutex, so a closure that
    /// calls other `Store` methods is the only writer in the transaction.
    pub fn transaction<T>(
        &self,
        body: impl FnOnce(&Self) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        self.exec_batch("BEGIN IMMEDIATE")?;
        match body(self) {
            Ok(value) => {
                self.exec_batch("COMMIT")?;
                Ok(value)
            }
            Err(error) => {
                let _ = self.exec_batch("ROLLBACK");
                Err(error)
            }
        }
    }

    /// Run a parameterized query and materialize every row.
    pub fn query_rows(
        &self,
        sql: &str,
        params: &[Value<'_>],
    ) -> Result<Vec<Vec<Cell>>, StoreError> {
        let mut statement = Statement::prepare(self.db, sql)?;
        statement.bind(params)?;

        let mut rows = Vec::new();
        loop {
            match statement.step()? {
                ffi::SQLITE_ROW => {
                    let columns = unsafe { ffi::sqlite3_column_count(statement.stmt) };
                    let mut row = Vec::with_capacity(columns.max(0) as usize);
                    for column in 0..columns {
                        row.push(unsafe { read_cell(statement.stmt, column) });
                    }
                    rows.push(row);
                }
                ffi::SQLITE_DONE => break,
                code => {
                    return Err(StoreError::Sqlite {
                        code,
                        message: unsafe { errmsg(self.db) },
                    });
                }
            }
        }

        statement.finish()?;
        Ok(rows)
    }

    /// Run a query that must return a single integer in its first column.
    pub fn query_i64(&self, sql: &str, params: &[Value<'_>]) -> Result<i64, StoreError> {
        let mut rows = self.query_rows(sql, params)?;
        let row = rows.pop().ok_or(StoreError::NoRows)?;
        let value = row.into_iter().next().ok_or(StoreError::NoRows)?;
        value.as_i64().ok_or(StoreError::NoRows)
    }

    /// Run a query that must return one text value in its first column.
    pub fn query_text(&self, sql: &str, params: &[Value<'_>]) -> Result<String, StoreError> {
        let mut rows = self.query_rows(sql, params)?;
        let row = rows.pop().ok_or(StoreError::NoRows)?;
        let value = row.into_iter().next().ok_or(StoreError::NoRows)?;
        Ok(match value {
            Cell::Text(text) => text,
            other => format!("{other:?}"),
        })
    }

    /// Close explicitly so callers can observe close-time errors.
    pub fn close(mut self) -> Result<(), StoreError> {
        let db = std::mem::replace(&mut self.db, ptr::null_mut());
        if db.is_null() {
            return Ok(());
        }
        let rc = unsafe { ffi::sqlite3_close_v2(db) };
        if rc == ffi::SQLITE_OK {
            Ok(())
        } else {
            Err(StoreError::Sqlite {
                code: rc,
                message: unsafe { errmsg(db) },
            })
        }
    }

    fn ensure(&self, rc: c_int) -> Result<(), StoreError> {
        if rc == ffi::SQLITE_OK {
            Ok(())
        } else {
            Err(StoreError::Sqlite {
                code: rc,
                message: unsafe { errmsg(self.db) },
            })
        }
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        if !self.db.is_null() {
            unsafe {
                ffi::sqlite3_close_v2(self.db);
            }
            self.db = ptr::null_mut();
        }
    }
}

struct Statement {
    stmt: *mut ffi::sqlite3_stmt,
    db: *mut ffi::sqlite3,
}

impl Statement {
    fn prepare(db: *mut ffi::sqlite3, sql: &str) -> Result<Self, StoreError> {
        let c_sql = CString::new(sql)?;
        let mut stmt = ptr::null_mut();
        let rc =
            unsafe { ffi::sqlite3_prepare_v2(db, c_sql.as_ptr(), -1, &mut stmt, ptr::null_mut()) };
        if rc == ffi::SQLITE_OK {
            Ok(Self { stmt, db })
        } else {
            Err(StoreError::Sqlite {
                code: rc,
                message: unsafe { errmsg(db) },
            })
        }
    }

    fn bind(&mut self, params: &[Value<'_>]) -> Result<(), StoreError> {
        let expected = unsafe { ffi::sqlite3_bind_parameter_count(self.stmt) }.max(0) as usize;
        if expected != params.len() {
            return Err(StoreError::ParameterCount {
                expected,
                actual: params.len(),
            });
        }

        for (offset, value) in params.iter().enumerate() {
            let index = (offset + 1) as c_int;
            let rc = unsafe {
                match value {
                    Value::Null => ffi::sqlite3_bind_null(self.stmt, index),
                    Value::Integer(number) => ffi::sqlite3_bind_int64(self.stmt, index, *number),
                    Value::Text(text) => {
                        if text.len() > c_int::MAX as usize {
                            return Err(StoreError::TooLarge("text parameter"));
                        }
                        ffi::sqlite3_bind_text(
                            self.stmt,
                            index,
                            text.as_ptr().cast::<c_char>(),
                            text.len() as c_int,
                            ffi::transient(),
                        )
                    }
                    Value::Blob(bytes) => {
                        if bytes.len() > c_int::MAX as usize {
                            return Err(StoreError::TooLarge("blob parameter"));
                        }
                        ffi::sqlite3_bind_blob(
                            self.stmt,
                            index,
                            bytes.as_ptr().cast::<c_void>(),
                            bytes.len() as c_int,
                            ffi::transient(),
                        )
                    }
                }
            };
            if rc != ffi::SQLITE_OK {
                return Err(StoreError::Sqlite {
                    code: rc,
                    message: unsafe { errmsg(self.db) },
                });
            }
        }

        Ok(())
    }

    fn step(&mut self) -> Result<c_int, StoreError> {
        let rc = unsafe { ffi::sqlite3_step(self.stmt) };
        if rc == ffi::SQLITE_ROW || rc == ffi::SQLITE_DONE {
            Ok(rc)
        } else {
            Err(StoreError::Sqlite {
                code: rc,
                message: unsafe { errmsg(self.db) },
            })
        }
    }

    fn finish(mut self) -> Result<(), StoreError> {
        let stmt = std::mem::replace(&mut self.stmt, ptr::null_mut());
        let rc = unsafe { ffi::sqlite3_finalize(stmt) };
        if rc == ffi::SQLITE_OK {
            Ok(())
        } else {
            Err(StoreError::Sqlite {
                code: rc,
                message: unsafe { errmsg(self.db) },
            })
        }
    }
}

impl Drop for Statement {
    fn drop(&mut self) {
        if !self.stmt.is_null() {
            unsafe {
                ffi::sqlite3_finalize(self.stmt);
            }
        }
    }
}

unsafe fn read_cell(stmt: *mut ffi::sqlite3_stmt, column: c_int) -> Cell {
    let kind = unsafe { ffi::sqlite3_column_type(stmt, column) };
    match kind {
        ffi::SQLITE_NULL => Cell::Null,
        ffi::SQLITE_INTEGER => Cell::Integer(unsafe { ffi::sqlite3_column_int64(stmt, column) }),
        ffi::SQLITE_TEXT => {
            let length = unsafe { ffi::sqlite3_column_bytes(stmt, column) }.max(0) as usize;
            let pointer = unsafe { ffi::sqlite3_column_text(stmt, column) };
            if pointer.is_null() || length == 0 {
                Cell::Text(String::new())
            } else {
                let bytes = unsafe { std::slice::from_raw_parts(pointer, length) };
                Cell::Text(String::from_utf8_lossy(bytes).into_owned())
            }
        }
        ffi::SQLITE_BLOB => {
            let length = unsafe { ffi::sqlite3_column_bytes(stmt, column) }.max(0) as usize;
            let pointer = unsafe { ffi::sqlite3_column_blob(stmt, column) }.cast::<u8>();
            if pointer.is_null() || length == 0 {
                Cell::Blob(Vec::new())
            } else {
                Cell::Blob(unsafe { std::slice::from_raw_parts(pointer, length) }.to_vec())
            }
        }
        _ => Cell::Real("unsupported-real".to_owned()),
    }
}

unsafe fn errmsg(db: *mut ffi::sqlite3) -> String {
    if db.is_null() {
        return "sqlite database handle is null".to_owned();
    }
    let pointer = unsafe { ffi::sqlite3_errmsg(db) };
    if pointer.is_null() {
        "unknown sqlite error".to_owned()
    } else {
        unsafe { CStr::from_ptr(pointer) }
            .to_string_lossy()
            .into_owned()
    }
}
