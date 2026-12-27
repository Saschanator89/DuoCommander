//! Bettet Symbol, Versionsangaben und Manifest in die Exe ein.

use std::path::PathBuf;

#[path = "src/icon.rs"]
mod icon;

const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security><requestedPrivileges>
      <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
    </requestedPrivileges></security>
  </trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application><supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/></application>
  </compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
    </windowsSettings>
  </application>
  <dependency><dependentAssembly>
    <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0"
      processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
  </dependentAssembly></dependency>
</assembly>"#;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/icon.rs");
    let path = PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("duocommander.ico");
    std::fs::write(&path, ico(&[16, 24, 32, 48, 64, 128])).unwrap();
    winresource::WindowsResource::new()
        .set_icon(path.to_str().unwrap())
        .set_manifest(MANIFEST)
        .set_language(0x0407)
        .set("ProductName", "DuoCommander")
        .set("FileDescription", "DuoCommander")
        .set("LegalCopyright", "")
        .compile()
        .unwrap();
}

/// ICO-Datei mit unkomprimierten 32-Bit-Bildern.
fn ico(sizes: &[usize]) -> Vec<u8> {
    let mut head = vec![0, 0, 1, 0, sizes.len() as u8, 0];
    let mut body = Vec::new();
    for &size in sizes {
        let rgba = icon::draw(size);
        let mask = size.div_ceil(32) * 4 * size;
        let bytes = 40 + size * size * 4 + mask;
        head.extend([size as u8, size as u8, 0, 0, 1, 0, 32, 0]);
        head.extend((bytes as u32).to_le_bytes());
        head.extend(((6 + 16 * sizes.len() + body.len()) as u32).to_le_bytes());

        body.extend(40u32.to_le_bytes());
        body.extend((size as i32).to_le_bytes());
        body.extend((size as i32 * 2).to_le_bytes());
        body.extend([1, 0, 32, 0]);
        body.extend([0; 24]);
        for y in (0..size).rev() {
            for p in rgba[y * size * 4..(y + 1) * size * 4].as_chunks::<4>().0 {
                body.extend([p[2], p[1], p[0], p[3]]);
            }
        }
        body.extend(std::iter::repeat_n(0u8, mask));
    }
    head.extend(body);
    head
}
