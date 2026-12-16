use std::fs;
use std::path::Path;

/// Copy only what the webview needs from the Electron build output into
/// `web/` (gitignored): the renderer and public assets. The OAuth client
/// file, source maps and the Electron main bundle are never served.
fn stage_web() {
    let root = Path::new("..").join("dist");
    let web = Path::new("web");
    println!("cargo:rerun-if-changed=../dist/renderer");
    println!("cargo:rerun-if-changed=../dist/assets");
    let renderer = root.join("renderer");
    if !renderer.join("index.html").is_file() {
        panic!("Run `npm run build` first: ../dist/renderer/index.html is missing.");
    }
    let _ = fs::remove_dir_all(web);
    for name in ["index.html", "app.js", "style.css", "setup.css"] {
        let from = renderer.join(name);
        if from.is_file() {
            let to = web.join("renderer").join(name);
            fs::create_dir_all(to.parent().unwrap()).unwrap();
            fs::copy(&from, &to).unwrap();
        }
    }
    copy_assets(&root.join("assets"), &web.join("assets"), true);
}

fn copy_assets(from: &Path, to: &Path, top: bool) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().to_string_lossy().to_string();
        let path = entry.path();
        if path.is_dir() {
            copy_assets(&path, &to.join(&name), false);
        } else if !(name.ends_with(".map") || top && name == "oauth-client.json") {
            fs::copy(&path, to.join(&name)).unwrap();
        }
    }
}

/// Mirror scripts/build.mjs: release builds embed only the public publisher
/// client; developer credentials never enter a release.
fn embed_oauth() {
    let release = std::env::var("PROFILE").as_deref() == Ok("release");
    let (id_var, secret_var) = if release {
        (
            "BUTLER_PUBLIC_GOOGLE_CLIENT_ID",
            "BUTLER_PUBLIC_GOOGLE_CLIENT_SECRET",
        )
    } else {
        ("BUTLER_GOOGLE_CLIENT_ID", "BUTLER_GOOGLE_CLIENT_SECRET")
    };
    for var in [
        "BUTLER_PUBLIC_GOOGLE_CLIENT_ID",
        "BUTLER_PUBLIC_GOOGLE_CLIENT_SECRET",
        "BUTLER_GOOGLE_CLIENT_ID",
        "BUTLER_GOOGLE_CLIENT_SECRET",
    ] {
        println!("cargo:rerun-if-env-changed={var}");
    }
    let value = |v: &str| {
        std::env::var(v)
            .unwrap_or_default()
            .replace(['\\', '"'], "")
    };
    let out = Path::new(&std::env::var("OUT_DIR").unwrap()).join("oauth-client.json");
    fs::write(
        out,
        format!(
            "{{\"clientId\":\"{}\",\"clientSecret\":\"{}\"}}",
            value(id_var),
            value(secret_var)
        ),
    )
    .unwrap();
}

fn main() {
    stage_web();
    embed_oauth();
    tauri_build::build()
}
