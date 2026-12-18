//! Incrusta `src/assets/ivms-web.ico` como icono del ejecutable en Windows
//! (Explorer, accesos directos y barra de tareas). En otros sistemas no hace
//! nada: el mismo icono se sirve como favicon desde el propio panel.

#[cfg(windows)]
use std::env;
#[cfg(windows)]
use std::path::PathBuf;
#[cfg(windows)]
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=src/assets/ivms-web.ico");
    println!("cargo:rerun-if-changed=build.rs");

    #[cfg(windows)]
    embed_icon();

    #[cfg(not(windows))]
    {}
}

#[cfg(windows)]
fn embed_icon() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap_or_default());
    let ico = manifest.join("src").join("assets").join("ivms-web.ico");
    if !ico.exists() {
        println!(
            "cargo:warning=no se encontró el icono en {}",
            ico.display()
        );
        return;
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap_or_default());
    let rc = out_dir.join("ivms-web-icon.rc");
    let obj = out_dir.join("ivms-web-icon.o");

    let ico_rc = ico.display().to_string().replace('\\', "/");
    let body = format!("1 ICON \"{}\"\r\n", ico_rc.replace('"', "\\\""));
    if std::fs::write(&rc, body).is_err() {
        println!("cargo:warning=no se pudo escribir el recurso del icono");
        return;
    }

    let Some(windres) = find_windres() else {
        println!("cargo:warning=windres no encontrado; el EXE queda sin icono incrustado");
        return;
    };

    let output = Command::new(&windres)
        .args(["-O", "coff", "-i"])
        .arg(&rc)
        .args(["-o"])
        .arg(&obj)
        .output();
    match output {
        Ok(o) if o.status.success() && obj.exists() => {
            println!("cargo:rustc-link-arg={}", obj.display());
        }
        Ok(o) => println!(
            "cargo:warning=windres falló ({})",
            String::from_utf8_lossy(&o.stderr).trim()
        ),
        Err(e) => println!("cargo:warning=no se pudo ejecutar windres: {e}"),
    }
}

#[cfg(windows)]
fn find_windres() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(v) = env::var("WINDRES") {
        if !v.trim().is_empty() {
            candidates.push(PathBuf::from(v));
        }
    }
    candidates.push(PathBuf::from("windres"));
    if let Ok(local) = env::var("LOCALAPPDATA") {
        candidates.push(
            PathBuf::from(local)
                .join("Programs")
                .join("mingw64")
                .join("bin")
                .join("windres.exe"),
        );
    }
    if let Ok(profile) = env::var("USERPROFILE") {
        candidates.push(
            PathBuf::from(profile)
                .join(".cargo")
                .join("bin")
                .join("windres.exe"),
        );
    }

    candidates.into_iter().find(|c| {
        Command::new(c)
            .arg("--version")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    })
}
