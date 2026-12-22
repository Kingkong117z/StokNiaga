fn main() {
    slint_build::compile("ui/main.slint").unwrap();

    #[cfg(target_os = "windows")]
    if std::path::Path::new("assets/icon.ico").exists() {
        let mut res = winres::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        res.compile().expect("Gagal menyematkan icon.ico ke exe");
    }
}
