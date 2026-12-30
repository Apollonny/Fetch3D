use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/fetch3d.ico");
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "windows" {
        return;
    }
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let ico_src = manifest_dir.join("assets").join("fetch3d.ico");
    if !ico_src.is_file() {
        println!("cargo:warning=assets/fetch3d.ico missing — skipping Windows exe icon");
        return;
    }

    // Stage RC + ICO into OUT_DIR (ASCII path on Windows machines with Unicode project folders).
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let ico_dst = out_dir.join("fetch3d.ico");
    let rc_path = out_dir.join("fetch3d.rc");
    let res_obj = out_dir.join("fetch3d_res.o");
    std::fs::copy(&ico_src, &ico_dst).expect("copy fetch3d.ico to OUT_DIR");
    std::fs::write(&rc_path, "1 ICON \"fetch3d.ico\"\n").expect("write fetch3d.rc");

    let windres_candidates = [
        "x86_64-w64-mingw32-windres",
        "llvm-windres",
        "windres",
    ];
    let Some(windres) = windres_candidates.iter().find(|bin| {
        Command::new(bin)
            .arg("--version")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    }) else {
        println!("cargo:warning=windres not found — skipping Windows exe icon");
        return;
    };

    let status = Command::new(windres)
        .current_dir(&out_dir)
        .args(["-i", "fetch3d.rc", "-O", "coff", "-o", "fetch3d_res.o"])
        .status()
        .expect("run windres");
    if !status.success() {
        panic!("windres failed with status {status}");
    }
    println!("cargo:rustc-link-arg-bins={}", res_obj.display());
}

