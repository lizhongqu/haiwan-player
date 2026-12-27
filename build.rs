//! Slint 界面编译，以及开发构建时把 libmpv-2.dll 放到可执行文件旁（不往 exe 里写入构建机路径）。

use std::path::{Path, PathBuf};

fn profile_dir_from_out_dir(out_dir: &Path) -> Option<PathBuf> {
    // OUT_DIR 形如 <target>/<profile>/build/<pkg>-<hash>/out，向上第 3 级即 <target>/<profile>
    out_dir.ancestors().nth(3).map(Path::to_path_buf)
}

fn main() {
    slint_build::compile("ui/app.slint").expect("编译 Slint 界面失败");

    let manifest_dir = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let src_dll = manifest_dir.join("lib").join("libmpv-2.dll");
    println!("cargo:rerun-if-changed={}", src_dll.display());

    let Some(out_dir) = std::env::var_os("OUT_DIR").map(PathBuf::from) else {
        return;
    };
    let Some(profile_dir) = profile_dir_from_out_dir(&out_dir) else {
        return;
    };
    let dst_dll = profile_dir.join("libmpv-2.dll");

    if !src_dll.is_file() {
        println!(
            "cargo:warning=未找到 {}；请运行 python scripts/fetch_mpv.py 获取 libmpv-2.dll",
            src_dll.display()
        );
        return;
    }

    let need_copy = match (src_dll.metadata(), dst_dll.metadata()) {
        (Ok(s), Ok(d)) => s.len() != d.len(),
        (Ok(_), Err(_)) => true,
        _ => false,
    };
    if need_copy {
        if let Err(e) = std::fs::copy(&src_dll, &dst_dll) {
            println!("cargo:warning=复制 libmpv-2.dll 到 {} 失败：{e}", dst_dll.display());
        }
    }
}
