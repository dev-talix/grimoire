fn main() {
    println!("cargo:rerun-if-changed=src/point.m");
    cc::Build::new().file("src/point.m").flag("-fobjc-arc").compile("point");
    println!("cargo:rustc-link-arg=-Wl,-weak_framework,ScreenCaptureKit");
    tauri_build::build()
}
