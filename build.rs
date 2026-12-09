use std::{env, fs, path::PathBuf};

fn main() {
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("integrations/herdr");
    let manifest = root.join("manifest.json");
    println!("cargo:rerun-if-changed={}", root.display());
    let data: serde_json::Value =
        serde_json::from_slice(&fs::read(&manifest).unwrap()).expect("valid herdr manifest");
    let mut source = format!("(include_bytes!({manifest:?}) as &[u8], &[\n");
    for file in data["files"].as_array().expect("herdr manifest files") {
        let name = file.as_str().expect("herdr file name");
        let path = root.join(name);
        source.push_str(&format!("    ({name:?}, include_bytes!({path:?})),\n"));
    }
    source.push_str("])\n");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("herdr.rs");
    fs::write(out, source).unwrap();
}
