// Иконка и свойства файла в ari.exe: без них Explorer и SmartScreen
// показывают стандартный пустой значок и пустые поля.
// shortcut: assets/ari.ico — копия шара темы «ария», при перерисовке шара
// скопировать data/icons/ari-pastel.ico заново.
fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    winresource::WindowsResource::new()
        .set_icon("assets/ari.ico")
        .set("FileDescription", "ari - web browser")
        .set("ProductName", "ari")
        .set("LegalCopyright", "ari")
        .compile()
        .expect("embed exe resources");
}
