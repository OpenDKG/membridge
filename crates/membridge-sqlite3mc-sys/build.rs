use std::env;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=CC");
    println!("cargo:rerun-if-env-changed=CFLAGS");

    let source_dir = sqlite3mc_src::source_dir();
    let source = source_dir.join(sqlite3mc_src::SOURCE_FILE);

    let mut build = cc::Build::new();
    build
        .file(&source)
        .include(source_dir)
        .define("SQLITE_ENABLE_FTS5", None)
        .define("SQLITE_ENABLE_RTREE", None)
        .define("SQLITE_ENABLE_MATH_FUNCTIONS", None)
        .define("SQLITE_DEFAULT_FOREIGN_KEYS", "1")
        .define("SQLITE_DQS", "0")
        .define("SQLITE_OMIT_LOAD_EXTENSION", None)
        .define("SQLITE_THREADSAFE", "1")
        .warnings(false);

    // SQLite3MC ships the Windows VFS and crypto code in the same amalgamation.
    // No OpenSSL, Perl or NASM is involved.
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        build.define("SQLITE_OS_WIN", "1");
        println!("cargo:rustc-link-lib=advapi32");
    }

    build.compile("sqlite3mc");
}
