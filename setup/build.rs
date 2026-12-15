// Внутрь ari-setup.exe кладутся: файлы dist\ari, WebView2Loader.dll и
// окно установки (setup-ui). WebView2Loader.dll нужна рядом с exe на старте,
// поэтому установщик распаковывает себя во временную папку и запускает оттуда.
use std::path::{Path, PathBuf};
use std::{env, fs};

fn collect(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
    for entry in fs::read_dir(dir).expect("dist\\ari не собран: сначала запустите pack.ps1") {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect(root, &path, out);
        } else {
            let name = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            out.push((name, path));
        }
    }
}

fn main() {
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("dist").join("ari");
    let mut files = Vec::new();
    collect(&root, &root, &mut files);
    files.sort();

    // [u16 len][имя][u32 size][данные] * n — без зависимостей и без zip
    let mut payload: Vec<u8> = Vec::new();
    for (name, path) in &files {
        let data = fs::read(path).unwrap();
        payload.extend((name.len() as u16).to_le_bytes());
        payload.extend(name.as_bytes());
        payload.extend((data.len() as u32).to_le_bytes());
        payload.extend(data);
        println!("cargo:rerun-if-changed={}", path.display());
    }
    fs::write(out_dir.join("payload.bin"), payload).unwrap();

    let ui = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("target")
        .join("release")
        .join("ari-setup-ui.exe");
    println!("cargo:rerun-if-changed={}", ui.display());
    fs::copy(&ui, out_dir.join("ui.exe"))
        .expect("сначала соберите setup-ui: cargo build --release --manifest-path setup-ui\\Cargo.toml");
    fs::copy(root.join("WebView2Loader.dll"), out_dir.join("loader.dll")).unwrap();

    winresource::WindowsResource::new()
        .set_icon("../assets/ari.ico")
        .set("FileDescription", "ari - setup")
        .set("ProductName", "ari")
        .set("LegalCopyright", "ari")
        .compile()
        .expect("embed exe resources");
}
