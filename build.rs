use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rustc-check-cfg=cfg(letcode_embedded_web)");
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let dist_dir = manifest_dir.join("web").join("dist");
    println!("cargo:rerun-if-changed={}", dist_dir.display());

    let require_embed = env::var_os("CARGO_FEATURE_EMBED_WEB").is_some();
    let index_exists = dist_dir.join("index.html").is_file()
        || dist_dir.join("index.html.br").is_file()
        || dist_dir.join("index.html.gz").is_file();

    if !index_exists {
        if require_embed {
            panic!(
                "feature `embed-web` requires built frontend assets in `{}`; run `pnpm --dir web build` first",
                dist_dir.display()
            );
        }
        return;
    }

    println!("cargo:rustc-cfg=letcode_embedded_web");
    let mut entries: BTreeMap<String, AssetGroup> = BTreeMap::new();
    collect_files(&dist_dir, &dist_dir, &mut entries);

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let out_path = out_dir.join("embedded_web_assets.rs");
    let mut file = fs::File::create(&out_path).expect("create embedded_web_assets.rs");

    writeln!(
        file,
        "struct EmbeddedAsset {{ path: &'static str, content_type: &'static str, raw: Option<&'static [u8]>, br: Option<&'static [u8]>, gz: Option<&'static [u8]> }}"
    )
    .unwrap();
    writeln!(file, "const EMBEDDED_ASSETS: &[EmbeddedAsset] = &[").unwrap();
    for (rel_path, group) in entries {
        let content_type = mime_for_path(&rel_path);
        let raw_expr = match group.raw {
            Some(path) => format!("Some(include_bytes!({:?}))", path.display().to_string()),
            None => "None".to_string(),
        };
        let br_expr = match group.br {
            Some(path) => format!("Some(include_bytes!({:?}))", path.display().to_string()),
            None => "None".to_string(),
        };
        let gz_expr = match group.gz {
            Some(path) => format!("Some(include_bytes!({:?}))", path.display().to_string()),
            None => "None".to_string(),
        };
        writeln!(
            file,
            "    EmbeddedAsset {{ path: {:?}, content_type: {:?}, raw: {}, br: {}, gz: {} }},",
            rel_path, content_type, raw_expr, br_expr, gz_expr
        )
        .unwrap();
    }
    writeln!(file, "];").unwrap();
}

#[derive(Default)]
struct AssetGroup {
    raw: Option<PathBuf>,
    br: Option<PathBuf>,
    gz: Option<PathBuf>,
}

fn collect_files(root: &Path, dir: &Path, out: &mut BTreeMap<String, AssetGroup>) {
    let Ok(read_dir) = fs::read_dir(dir) else {
        return;
    };
    for entry in read_dir.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_files(root, &path, out);
            continue;
        }
        if !path.is_file() {
            continue;
        }
        println!("cargo:rerun-if-changed={}", path.display());
        let rel = path
            .strip_prefix(root)
            .expect("asset inside dist dir")
            .to_string_lossy()
            .replace('\\', "/");
        if let Some(base) = rel.strip_suffix(".br") {
            out.entry(base.to_string()).or_default().br = Some(path);
        } else if let Some(base) = rel.strip_suffix(".gz") {
            out.entry(base.to_string()).or_default().gz = Some(path);
        } else {
            out.entry(rel).or_default().raw = Some(path);
        }
    }
}

fn mime_for_path(path: &str) -> &'static str {
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "application/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "webmanifest" => "application/manifest+json; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "webp" => "image/webp",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}
