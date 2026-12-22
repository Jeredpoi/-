//! Значок, версия и манифест внутри Isle.exe. Собирается только на Windows: с Linux запускаем лишь проверку кода.

const MANIFEST: &str = r#"<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3"><security><requestedPrivileges>
    <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
  </requestedPrivileges></security></trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1"><application>
    <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
  </application></compatibility>
</assembly>"#;

/// Строки, файлы и проверки для «Переезда в цифрах» — каждая сборка считает их сама.
fn count() {
    println!("cargo:rerun-if-changed=src");
    let (mut lines, mut files, mut tests) = (0, 0, 0);
    for f in std::fs::read_dir("src").expect("нет папки src").flatten() {
        if f.path().extension().is_some_and(|e| e == "rs") {
            let text = std::fs::read_to_string(f.path()).expect("файл кода не прочитался");
            files += 1;
            lines += text.lines().count();
            tests += text.lines().filter(|l| l.trim() == "#[test]").count();
        }
    }
    let out = std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("stats.rs");
    let code = format!("pub const LINES: u32 = {lines};\npub const FILES: u32 = {files};\npub const TESTS: u32 = {tests};\n");
    std::fs::write(out, code).expect("цифры не записались");
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/app.ico");
    println!("cargo:rerun-if-env-changed=ISLE_VERSION");
    count();
    if !cfg!(windows) {
        return;
    }
    let ver = std::env::var("ISLE_VERSION").unwrap_or_else(|_| env!("CARGO_PKG_VERSION").into());
    let num = ver
        .split('.')
        .chain(["0", "0", "0"])
        .take(4)
        .fold(0u64, |n, p| n << 16 | p.parse::<u16>().unwrap_or(0) as u64);
    let mut r = winresource::WindowsResource::new();
    r.set_icon("assets/app.ico")
        .set_language(0x0419)
        .set("ProductName", "Isle")
        .set("FileDescription", "Isle")
        .set("CompanyName", "Jeredpoi")
        .set("OriginalFilename", "Isle.exe")
        .set("FileVersion", &ver)
        .set("ProductVersion", &ver)
        .set_version_info(winresource::VersionInfo::FILEVERSION, num)
        .set_version_info(winresource::VersionInfo::PRODUCTVERSION, num)
        .set_manifest(MANIFEST);
    r.compile().expect("ресурсы Isle.exe не собрались");
}
