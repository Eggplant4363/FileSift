//! 构建脚本：Windows 下把 assets/app.ico 嵌入 exe（windres），
//! 任务栏 / 资源管理器 / 标题栏回退图标都取自 exe 资源。
use std::process::Command;

fn main() {
    #[cfg(windows)]
    {
        let manifest = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let ico = manifest.join("assets").join("app.ico");
        let out_dir = std::env::var("OUT_DIR").expect("OUT_DIR not set");
        let out_dir = std::path::Path::new(&out_dir);
        let rc = out_dir.join("app_icon.rc");
        let obj = out_dir.join("app_icon.o");
        let ico_path = ico.display().to_string().replace('\\', "/");
        std::fs::write(&rc, format!("MAINICON ICON \"{ico_path}\"\n")).expect("write rc");
        let status = Command::new("windres")
            .arg("-O")
            .arg("coff")
            .arg("-i")
            .arg(rc.to_string_lossy().as_ref())
            .arg("-o")
            .arg(obj.to_string_lossy().as_ref())
            .status()
            .expect("windres not found (需要 mingw64 在 PATH)");
        assert!(status.success(), "windres failed");
        println!("cargo:rustc-link-arg={}", obj.display());
        println!("cargo:rerun-if-changed={}", ico.display());
    }
}