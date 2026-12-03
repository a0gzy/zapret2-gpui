use std::path::Path;

fn main() {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let profile = std::env::var("PROFILE").unwrap_or_default();

    if target_os == "windows" && profile == "release" {
        // Ensure app.rc resource definition points to app.manifest (ID 1, RT_MANIFEST = 24)
        if !Path::new("app.rc").exists() {
            std::fs::write("app.rc", "1 24 \"app.manifest\"\n").unwrap();
        }

        println!("cargo:rerun-if-changed=app.manifest");
        println!("cargo:rerun-if-changed=app.rc");

        // Compile and embed the UAC manifest requiring Administrator privileges directly into the PE executable
        // Not for zapret2-gpui: gpui embeds its own manifest, and two
        // manifests in one executable do not link.
        embed_resource::compile_for("app.rc", ["zapret2", "zapret2-svc"], embed_resource::NONE);
    }

    // The gpui window: icon only. gpui embeds its own manifest and loads
    // icon resource 1 for the window and the taskbar.
    if target_os == "windows" && std::env::var_os("CARGO_FEATURE_GPUI_UI").is_some() {
        println!("cargo:rerun-if-changed=gui.rc");
        println!("cargo:rerun-if-changed=icons/icon.ico");
        embed_resource::compile_for("gui.rc", ["zapret2-gpui"], embed_resource::NONE);
    }

    // Self-extracting native build (scripts/build_dist.ps1): the engine
    // files are zipped into ZAPRET2_PAYLOAD and embedded into zapret2-egui,
    // which unpacks them next to itself on first start. Without the
    // variable the payload is empty and nothing is embedded.
    println!("cargo:rerun-if-env-changed=ZAPRET2_PAYLOAD");
    let out_dir = std::env::var("OUT_DIR").expect("OUT_DIR is set by cargo");
    let payload = Path::new(&out_dir).join("payload.zip");
    match std::env::var("ZAPRET2_PAYLOAD") {
        Ok(source) if !source.is_empty() => {
            println!("cargo:rerun-if-changed={source}");
            std::fs::copy(&source, &payload).expect("copy ZAPRET2_PAYLOAD");
        }
        _ => std::fs::write(&payload, []).expect("write empty payload"),
    }

}

