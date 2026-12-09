//! Embeds the Windows application icon and version resource into `arke-pilot.exe`.

#![expect(
    clippy::panic,
    reason = "build script panics on resource compilation failure"
)]

use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=pilot.rc");
    println!("cargo:rerun-if-changed=assets/brand/pilot.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default());
    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.1.0".to_owned());
    let numbers: Vec<u32> = version
        .split(['-', '+'])
        .next()
        .unwrap_or_default()
        .split('.')
        .map(|n| n.parse().unwrap_or(0))
        .chain(std::iter::repeat(0))
        .take(4)
        .collect();
    let file_version = numbers
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(",");

    let icon = manifest.join("assets/brand/pilot.ico");
    let template = std::fs::read_to_string(manifest.join("pilot.rc"))
        .unwrap_or_else(|err| panic!("cannot read pilot.rc: {err}"));
    let rc = template
        .replace("@ICON@", &icon.display().to_string().replace('\\', "/"))
        .replace("@FILEVERSION@", &file_version)
        .replace("@VERSION@", &version);
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap_or_default()).join("pilot.rc");
    std::fs::write(&out, rc).unwrap_or_else(|err| panic!("cannot write {}: {err}", out.display()));
    embed_resource::compile(&out, embed_resource::NONE)
        .manifest_optional()
        .unwrap_or_else(|err| panic!("cannot compile Windows resource pilot.rc: {err}"));
}
