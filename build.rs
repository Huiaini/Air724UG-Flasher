//! 构建脚本：把 assets/（下载器、驱动、图标）压缩内嵌进 exe；可用时用 windres 嵌入图标与版本资源。
//! 注意：固件（.pac）绝不内嵌，程序必须由用户手动选择/加载固件；`assets/fw` 目录即使存在也会被跳过。
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

fn collect(base: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let p = e.path();
        if p.is_dir() {
            // 固件目录永不内嵌（避免固件泄露）；下载器、驱动内嵌：开箱即用，运行时按需解包到临时目录
            if e.file_name().to_string_lossy().eq_ignore_ascii_case("fw") {
                continue;
            }
            collect(base, &p, out);
        } else if p.is_file() {
            let rel = p
                .strip_prefix(base)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            out.push((rel, p));
        }
    }
}

fn main() {
    let manifest = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    let assets_dir = Path::new(&manifest).join("assets");
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=CARGO_PKG_VERSION");
    println!("cargo:rerun-if-changed={}", assets_dir.display());

    let mut files: Vec<(String, PathBuf)> = Vec::new();
    collect(&assets_dir, &assets_dir, &mut files);
    files.sort();

    let comp_dir = out_dir.join("assets_z");
    let _ = fs::create_dir_all(&comp_dir);
    let mut code = String::new();
    code.push_str("#[derive(Clone, Copy)]\npub struct Asset { pub rel: &'static str, pub size: u64, pub data: &'static [u8] }\n");
    code.push_str("pub static ASSETS: &[Asset] = &[\n");
    let mut total_raw: u64 = 0;
    let mut total_z: usize = 0;
    for (rel, path) in &files {
        println!("cargo:rerun-if-changed={}", path.display());
        let data = fs::read(path).unwrap();
        total_raw += data.len() as u64;
        let mut enc = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
        enc.write_all(&data).unwrap();
        let z = enc.finish().unwrap();
        total_z += z.len();
        let zname = format!("{}.z", rel.replace(['/', '\\', '.'], "_"));
        let zpath = comp_dir.join(&zname);
        fs::write(&zpath, &z).unwrap();
        let zstr = zpath.to_string_lossy().replace('\\', "/");
        code.push_str(&format!(
            "    Asset {{ rel: {:?}, size: {}, data: include_bytes!({:?}) }},\n",
            rel,
            data.len(),
            zstr
        ));
    }
    code.push_str("];\n");
    fs::write(out_dir.join("assets_gen.rs"), code).unwrap();
    println!(
        "cargo:warning=assets embedded: {} files, raw {} bytes -> compressed {} bytes",
        files.len(),
        total_raw,
        total_z
    );

    // 图标 + 版本资源（windres 可用时）：右键属性里可见版本号与作者「晓白.JoCry」
    let icon = assets_dir.join("icon.ico");
    if icon.is_file() {
        let rc = out_dir.join("res.rc");
        let pkg_ver = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".to_string());
        let nums: Vec<u32> = pkg_ver
            .split('.')
            .map(|s| s.chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse().unwrap_or(0))
            .collect();
        let v4 = format!(
            "{},{},{},{}",
            nums.first().copied().unwrap_or(0),
            nums.get(1).copied().unwrap_or(0),
            nums.get(2).copied().unwrap_or(0),
            0
        );
        let rc_txt = format!(
            "1 ICON \"{icon}\"\n\
             1 VERSIONINFO\n\
             FILEVERSION {v4}\n\
             PRODUCTVERSION {v4}\n\
             FILEFLAGSMASK 0x3fL\n\
             FILEFLAGS 0x0L\n\
             FILEOS 0x40004L\n\
             FILETYPE 0x1L\n\
             FILESUBTYPE 0x0L\n\
             BEGIN\n\
             \x20 BLOCK \"StringFileInfo\"\n\
             \x20 BEGIN\n\
             \x20   BLOCK \"080404b0\"\n\
             \x20   BEGIN\n\
             \x20     VALUE \"CompanyName\", \"晓白.JoCry\"\n\
             \x20     VALUE \"Author\", \"晓白.JoCry\"\n\
             \x20     VALUE \"FileDescription\", \"合宙 8910 模块一键刷机\"\n\
             \x20     VALUE \"FileVersion\", \"{ver}\"\n\
             \x20     VALUE \"ProductVersion\", \"{ver}\"\n\
             \x20     VALUE \"InternalName\", \"luat8910-flasher\"\n\
             \x20     VALUE \"OriginalFilename\", \"合宙8910模块一键刷机.exe\"\n\
             \x20     VALUE \"ProductName\", \"合宙 8910 模块一键刷机\"\n\
             \x20     VALUE \"LegalCopyright\", \"Copyright (C) 2026 晓白.JoCry\"\n\
             \x20   END\n\
             \x20 END\n\
             \x20 BLOCK \"VarFileInfo\"\n\
             \x20 BEGIN\n\
             \x20   VALUE \"Translation\", 0x0804, 1200\n\
             \x20 END\n\
             END\n",
            icon = icon.to_string_lossy().replace('\\', "/"),
            v4 = v4,
            ver = pkg_ver,
        );
        fs::write(&rc, rc_txt).unwrap();
        let obj = out_dir.join("res.o");
        let mut cands: Vec<String> = Vec::new();
        if let Ok(v) = std::env::var("WINDRES") {
            cands.push(v);
        }
        cands.push("windres".to_string());
        if let Ok(home) = std::env::var("USERPROFILE") {
            cands.push(format!("{}/.rust-tools/mingw/bin/windres.exe", home.replace('\\', "/")));
        }
        // windres 需要 C 预处理器；用 rustc 现编一个只回显文件内容的极简预处理器，
        // 避免依赖 MinGW 的 gcc / cpp。
        // windres 内部用未加引号的命令行调用预处理器，路径不能含空格，放到临时目录
        let pp_dir = std::env::temp_dir();
        let pp_src = pp_dir.join("luat8910_rc_preproc.rs");
        let pp_exe = pp_dir.join("luat8910_rc_preproc.exe");
        let _ = fs::write(
            &pp_src,
            r#"use std::io::Write;
fn main() {
    let mut inp = None;
    for a in std::env::args().skip(1) {
        if !a.starts_with('-') { inp = Some(a); }
    }
    if let Some(i) = inp {
        if let Ok(data) = std::fs::read(&i) { let _ = std::io::stdout().write_all(&data); }
    }
}
"#,
        );
        let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".to_string());
        let _ = std::process::Command::new(rustc)
            .args(["-O"])
            .arg(&pp_src)
            .arg("-o")
            .arg(&pp_exe)
            .output();
        let mut done = false;
        for windres in &cands {
            let mut cmd = std::process::Command::new(windres);
            if pp_exe.is_file() {
                cmd.arg("--preprocessor").arg(&pp_exe);
            }
            match cmd
                .args(["--codepage=65001", "-i"])
                .arg(&rc)
                .arg("-o")
                .arg(&obj)
                .arg("-O")
                .arg("coff")
                .output()
            {
                Ok(o) if o.status.success() => {
                    println!("cargo:rustc-link-arg={}", obj.display());
                    done = true;
                    break;
                }
                Ok(o) => {
                    println!(
                        "cargo:warning=windres({}) 失败: {}",
                        windres,
                        String::from_utf8_lossy(&o.stderr).trim()
                    );
                }
                Err(e) => {
                    println!("cargo:warning=windres({}) 不可用: {}", windres, e);
                }
            }
        }
        if !done {
            println!("cargo:warning=跳过图标/版本资源（未找到可用 windres）");
        }
    }
}
