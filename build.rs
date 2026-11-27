fn main() {
    // Tanpa manifest, Windows menolak jendela anak berlapis.
    embed_manifest::embed_manifest(embed_manifest::new_manifest("Zov.App"))
        .expect("gagal menanam manifest");
    // Icon dan info versi zov.exe (Explorer, Task Manager, Properties > Details).
    let v = env!("CARGO_PKG_VERSION");
    let nums: Vec<&str> = v.split(['.', '-', '+']).take(3).collect();
    embed_resource::compile(
        "assets/zov.rc",
        [
            format!("ZOV_VER={},0", nums.join(",")),
            format!("ZOV_VER_STR=\"{v}\""),
        ],
    )
    .manifest_optional()
    .expect("gagal menanam icon dan info versi");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=Cargo.toml");
    println!("cargo:rerun-if-changed=assets/zov.rc");
    println!("cargo:rerun-if-changed=assets/zov.ico");
    println!("cargo:rerun-if-changed=ui/settings.slint");
    slint_build::compile("ui/settings.slint").expect("gagal mengompilasi ui/settings.slint");
}
