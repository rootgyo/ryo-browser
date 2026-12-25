fn main() {
    println!("cargo:rerun-if-changed=assets\\ryo.ico");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let mut resource = winres::WindowsResource::new();
    resource
        .set_icon(r"assets\ryo.ico")
        .set("OriginalFilename", "ryo.exe")
        .set("ProductName", "Ryo")
        .set("FileDescription", "Ryo Browser");
    resource
        .compile()
        .expect("Не удалось встроить иконку Ryo в Windows-приложение");
}
