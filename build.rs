//! On Windows: ternarycode.exe's icon and version information (Explorer, the taskbar, Start menu
//! shortcuts, the installer).

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    #[cfg(target_os = "macos")]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rerun-if-changed=src/dictation.m");
        cc::Build::new().file("src/dictation.m").flag("-fobjc-arc").flag("-fblocks").compile("tc_dictation");
        for lib in ["Foundation","AVFoundation","Speech"] {
            println!("cargo:rustc-link-lib=framework={lib}");
        }
    }
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=packaging/windows/ternarycode.ico");
        let mut res = winresource::WindowsResource::new();
        res.set_icon("packaging/windows/ternarycode.ico");
        res.set("ProductName", "TernaryCode");
        res.set("FileDescription", "TernaryCode");
        res.set("LegalCopyright", "MIT License");
        res.compile().expect("Windows resources (icon, version)");
    }
}
