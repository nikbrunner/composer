fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rerun-if-changed=src/macos.m");
        let mut native = cc::Build::new();
        if cfg!(feature = "resident-test") {
            native.define("COMPOSER_RESIDENT_TEST", None);
        }
        native
            .file("src/macos.m")
            .flag("-fobjc-arc")
            .compile("draft_macos");
        for framework in ["AppKit", "ApplicationServices", "Carbon"] {
            println!("cargo:rustc-link-lib=framework={framework}");
        }
    }
}
