fn main() {
    #[cfg(target_os = "linux")]
    web_extension();
    tauri_build::build()
}

/// Sayfa islemine yuklenen kucuk C eklentisi (linux/frostweb.c): islem kimligi ve soguk uyku icin.
/// Paket onu /usr/lib/frost-browser/web altina koyar; gelistirmede gen/linux/web altindan okunur.
#[cfg(target_os = "linux")]
fn web_extension() {
    use std::process::Command;
    println!("cargo:rerun-if-changed=linux/frostweb.c");
    println!("cargo:rustc-link-lib=secret-1");
    let dir = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("gen/linux/web");
    std::fs::create_dir_all(&dir).expect("gen/linux/web");
    let flags = Command::new("pkg-config").args(["--cflags", "--libs", "webkit2gtk-web-extension-4.1"]).output().expect("pkg-config yok");
    assert!(flags.status.success(), "webkit2gtk-web-extension-4.1 gelistirme paketi yok");
    let flags = String::from_utf8_lossy(&flags.stdout).into_owned();
    let ok = Command::new(std::env::var("CC").unwrap_or_else(|_| "cc".into()))
        .args(["-shared", "-fPIC", "-O2", "-Wall", "-o"]).arg(dir.join("libfrostweb.so")).arg("linux/frostweb.c")
        .args(flags.split_whitespace()).status().expect("C derleyicisi yok");
    assert!(ok.success(), "libfrostweb.so derlenemedi");
}
