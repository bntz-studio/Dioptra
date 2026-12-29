//! Incrusta el icono y los datos del programa con el compilador de recursos de Windows.

use std::path::{Path, PathBuf};
use std::process::Command;

fn resource_compiler() -> Option<PathBuf> {
    let base = Path::new(&std::env::var_os("ProgramFiles(x86)")?).join("Windows Kits\\10\\bin");
    let versions = std::fs::read_dir(base).ok()?.flatten().map(|e| e.path().join("x64\\rc.exe"));
    versions.filter(|p| p.exists()).max()
}

fn main() {
    println!("cargo:rerun-if-changed=assets");
    println!("cargo:rerun-if-changed=build.rs");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("dioptra.res");
    let built = resource_compiler().is_some_and(|rc| {
        let run = Command::new(rc).arg("/nologo").arg("/fo").arg(&out).arg("assets\\dioptra.rc").status();
        run.is_ok_and(|s| s.success())
    });
    if built {
        println!("cargo:rustc-link-arg-bins={}", out.display());
    } else {
        println!("cargo:warning=No se pudo incrustar el icono: falta rc.exe del SDK de Windows");
    }
}
