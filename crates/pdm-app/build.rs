use std::env;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

fn collect_files(base: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
    println!("cargo:rerun-if-changed={}", dir.display());
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            collect_files(base, &path, out);
        } else if path.is_file() {
            println!("cargo:rerun-if-changed={}", path.display());
            if let Ok(rel) = path.strip_prefix(base) {
                let rel_str = rel.to_string_lossy().replace('\\', "/");
                out.push((rel_str, path));
            }
        }
    }
}

fn generate_embedded_extensions() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let ext_root = manifest_dir
        .parent()
        .and_then(Path::parent)
        .unwrap()
        .join("browsers-extension");

    let mut files = Vec::new();
    for browser in ["chrome", "edge", "firefox"] {
        let dir = ext_root.join(browser);
        if dir.is_dir() {
            collect_files(&ext_root, &dir, &mut files);
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let dest = out_dir.join("embedded_extensions.rs");
    let mut f = fs::File::create(&dest).expect("create embedded_extensions.rs");
    writeln!(f, "pub const EMBEDDED_EXTENSIONS: &[(&str, &[u8])] = &[").unwrap();
    for (rel, abs) in &files {
        let abs_str = abs.to_string_lossy().replace('\\', "/");
        writeln!(f, "    ({rel:?}, include_bytes!({abs_str:?})),").unwrap();
    }
    writeln!(f, "];").unwrap();
}

fn main() {
    generate_embedded_extensions();

    #[cfg(target_os = "windows")]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("icons/icon.ico");
        if let Err(e) = res.compile() {
            println!("cargo:warning=failed to embed Windows icon resource: {e}");
        }
    }
}
