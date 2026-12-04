fn main() {
    #[cfg(target_os = "windows")]
    {
        println!("cargo:rustc-link-arg-bins=/SUBSYSTEM:WINDOWS,6.00");
        println!("cargo:rustc-link-arg-bins=/ENTRY:mainCRTStartup");
    }
}
