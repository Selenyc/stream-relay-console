use std::{env, fs, path::PathBuf};

fn main() {
    tauri_build::build();
    println!("cargo:rerun-if-changed=../dist");

    // Cargo and Tauri dev run the executable directly from the debug profile directory.
    // Keep the same layout as the portable ZIP for local development.
    if env::var("PROFILE").as_deref() == Ok("debug") {
        let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo OUT_DIR"));
        let profile_dir = out_dir.ancestors().nth(3).expect("Cargo profile directory");
        let scripts_dir = profile_dir.join("console").join("scripts");
        fs::create_dir_all(&scripts_dir).expect("create debug script directory");
        for name in ["remote-action.ps1", "install-tasks.ps1"] {
            let source = format!("../scripts/{name}");
            println!("cargo:rerun-if-changed={source}");
            fs::copy(source, scripts_dir.join(name)).expect("copy bundled debug script");
        }
    }
}
