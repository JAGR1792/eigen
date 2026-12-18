fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=assets/icon.png");

    #[cfg(target_os = "windows")]
    {
        // Embebe el icono en Windows si windres está disponible en el entorno.
        if std::process::Command::new("windres")
            .arg("--version")
            .output()
            .is_ok()
        {
            if let Ok(out_dir) = std::env::var("OUT_DIR") {
                let rc_path = format!("{out_dir}/eigen.rc");
                let res_path = format!("{out_dir}/eigen.res");
                if std::fs::write(&rc_path, "1 ICON \"assets/icon.ico\"\n").is_ok() {
                    let ok = std::process::Command::new("windres")
                        .args([&rc_path, "-O", "coff", "-o", &res_path])
                        .status()
                        .is_ok_and(|s| s.success());
                    if ok {
                        println!("cargo:rustc-link-arg={res_path}");
                    }
                }
            }
        }
    }
}
