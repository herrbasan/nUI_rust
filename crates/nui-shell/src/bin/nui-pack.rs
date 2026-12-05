//! `nui-pack`: turn a release build into a setup file and its manifest.
//!
//! ```text
//! nui-pack --id SoundAppR --manifest crates\soundapp\Cargo.toml ^
//!          --app-dir dist\soundapp_r --setup target\release\soundapp_r_setup.exe ^
//!          --out dist [--tag v0.2.9] [--algorithm lzms]
//! ```
//!
//! Writes `<out>\<id>-<version>-setup.exe` and `<out>\latest.json`. The
//! payload-free setup program is added to the payload as `app\setup.exe`, so a
//! later uninstall can start from the install folder; `--app-dir` itself is
//! never modified.

use std::path::{Path, PathBuf};

use nui_shell::hash;
use nui_shell::json::Json;
use nui_shell::setup::payload::{
    assemble_setup, build_payload, DEFAULT_CHUNK, ALG_LZMS, ALG_XPRESS_HUFF,
};

fn main() {
    if let Err(e) = run() {
        eprintln!("nui-pack: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let args = Args::parse()?;
    let version = match &args.version {
        Some(v) => v.clone(),
        None => read_version(&args.manifest)?,
    };
    if !is_semver(&version) {
        return Err(format!("'{version}' is not a major.minor.patch version"));
    }
    if let Some(tag) = &args.tag {
        if tag != &format!("v{version}") {
            return Err(format!("tag {tag} does not match version {version}"));
        }
    }
    let algorithm = match args.algorithm.as_deref() {
        None | Some("xpress-huff") => ALG_XPRESS_HUFF,
        Some("lzms") => ALG_LZMS,
        Some(other) => return Err(format!("unknown algorithm '{other}' (use xpress-huff or lzms)")),
    };

    std::fs::create_dir_all(&args.out)
        .map_err(|e| format!("cannot create {}: {e}", args.out.display()))?;

    // The payload: the app directory, then the payload-free setup program.
    let mut files = Vec::new();
    collect(&args.app_dir, &args.app_dir, &mut files)?;
    if files.iter().any(|(path, _)| path == "setup.exe") {
        return Err("the app directory already contains setup.exe; remove it and try again".to_string());
    }
    if !args.app_dir.join("setup.exe").exists() {
        let setup_bytes = std::fs::read(&args.setup)
            .map_err(|e| format!("cannot read {}: {e}", args.setup.display()))?;
        files.push(("setup.exe".to_string(), setup_bytes));
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    if files.is_empty() {
        return Err(format!("{} is empty", args.app_dir.display()));
    }

    let install_size: u64 = files.iter().map(|(_, b)| b.len() as u64).sum();
    let payload = build_payload(&version, algorithm, DEFAULT_CHUNK, &files)?;

    let image = std::fs::read(&args.setup)
        .map_err(|e| format!("cannot read {}: {e}", args.setup.display()))?;
    let file_name = format!("{}-{version}-setup.exe", args.id);
    let out_file = args.out.join(&file_name);
    let (digest, size) = assemble_setup(&image, &payload, &out_file)?;

    let manifest = Json::obj(vec![
        Json::str("version", version.clone()),
        Json::str("tag", args.tag.clone().unwrap_or_else(|| format!("v{version}"))),
        Json::str("file", file_name.clone()),
        Json::str("sha256", hash::to_hex(&digest)),
        Json::int("size", size as i64),
        Json::int("install_size", install_size as i64),
    ]);
    let manifest_path = args.out.join("latest.json");
    write_text(&manifest_path, &manifest.dump_pretty())?;

    let ratio = if install_size > 0 {
        payload.len() as f64 * 100.0 / install_size as f64
    } else {
        0.0
    };
    println!("setup file   {}", out_file.display());
    println!("  files      {}", files.len());
    println!("  install    {:.1} MB", install_size as f64 / (1024.0 * 1024.0));
    println!("  package    {:.1} MB ({:.0}% of install)", size as f64 / (1024.0 * 1024.0), ratio);
    println!("  sha256     {}", hash::to_hex(&digest));
    println!("manifest     {}", manifest_path.display());
    Ok(())
}

struct Args {
    id: String,
    manifest: PathBuf,
    app_dir: PathBuf,
    setup: PathBuf,
    out: PathBuf,
    tag: Option<String>,
    algorithm: Option<String>,
    version: Option<String>,
}

impl Args {
    fn parse() -> Result<Self, String> {
        let mut id = None;
        let mut manifest = None;
        let mut app_dir = None;
        let mut setup = None;
        let mut out = None;
        let mut tag = None;
        let mut algorithm = None;
        let mut version = None;
        let mut args = std::env::args().skip(1);
        while let Some(key) = args.next() {
            let mut value = || args.next().ok_or_else(|| format!("{key} needs a value"));
            match key.as_str() {
                "--id" => id = Some(value()?),
                "--manifest" => manifest = Some(PathBuf::from(value()?)),
                "--app-dir" => app_dir = Some(PathBuf::from(value()?)),
                "--setup" => setup = Some(PathBuf::from(value()?)),
                "--out" => out = Some(PathBuf::from(value()?)),
                "--tag" => tag = Some(value()?),
                "--algorithm" => algorithm = Some(value()?),
                "--version" => version = Some(value()?),
                "-h" | "--help" => {
                    println!("nui-pack --id <Id> --manifest <Cargo.toml> --app-dir <dir> --setup <exe> --out <dir> [--tag vX.Y.Z] [--algorithm lzms|xpress-huff] [--version X.Y.Z]");
                    std::process::exit(0);
                }
                other => return Err(format!("unknown argument '{other}'")),
            }
        }
        Ok(Self {
            id: id.ok_or("--id is required")?,
            manifest: manifest.ok_or("--manifest is required")?,
            app_dir: app_dir.ok_or("--app-dir is required")?,
            setup: setup.ok_or("--setup is required")?,
            out: out.ok_or("--out is required")?,
            tag,
            algorithm,
            version,
        })
    }
}

/// The `version` value under `[package]` in a Cargo manifest.
fn read_version(manifest: &Path) -> Result<String, String> {
    let text = std::fs::read_to_string(manifest)
        .map_err(|e| format!("cannot read {}: {e}", manifest.display()))?;
    let mut in_package = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_package = trimmed == "[package]";
            continue;
        }
        if in_package {
            if let Some(rest) = trimmed.strip_prefix("version") {
                let rest = rest.trim_start();
                if let Some(rest) = rest.strip_prefix('=') {
                    let value = rest.trim().trim_matches('"');
                    if !value.is_empty() {
                        return Ok(value.to_string());
                    }
                }
            }
        }
    }
    Err(format!("{} has no [package] version", manifest.display()))
}

fn is_semver(version: &str) -> bool {
    let parts: Vec<&str> = version.split('.').collect();
    parts.len() == 3 && parts.iter().all(|p| p.parse::<u32>().is_ok())
}

/// Every file under `dir`, as `/`-separated paths relative to `root`.
fn collect(root: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) -> Result<(), String> {
    let entries =
        std::fs::read_dir(dir).map_err(|e| format!("cannot list {}: {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("{}: {e}", dir.display()))?;
        let path = entry.path();
        if path.is_dir() {
            collect(root, &path, out)?;
        } else {
            let relative = path
                .strip_prefix(root)
                .map_err(|_| format!("{} is not under {}", path.display(), root.display()))?
                .to_string_lossy()
                .replace('\\', "/");
            let bytes = std::fs::read(&path)
                .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
            out.push((relative, bytes));
        }
    }
    Ok(())
}

fn write_text(path: &Path, text: &str) -> Result<(), String> {
    std::fs::write(path, text).map_err(|e| format!("cannot write {}: {e}", path.display()))
}
