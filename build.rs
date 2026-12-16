fn main() {
    println!("cargo:rerun-if-changed=assets/simge.ico");
    // Build scripts run on the host, so the target is read from the environment.
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows") {
        winresource::WindowsResource::new()
            .set_icon("assets/simge.ico")
            .set("ProductName", "Ne Değişti")
            .set("FileDescription", "Ne Değişti")
            .compile()
            .expect("the icon resource could not be compiled");
    }
}
