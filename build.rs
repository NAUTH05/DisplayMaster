fn main() {
    println!("cargo:rerun-if-changed=app.manifest");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_manifest_file("app.manifest")
            .set("ProductName", "DisplayMaster")
            .set("FileDescription", "DisplayMaster - Rust monitor manager")
            .compile()
            .expect("compile Windows resources");
    }
}
