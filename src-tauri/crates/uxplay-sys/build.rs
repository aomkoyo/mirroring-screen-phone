//! Builds vendored UxPlay (lib/, playfair, llhttp), libplist and, on Windows,
//! pthreads-win32 as static libraries with the `cc` crate (no cmake needed).
use std::env;
use std::path::{Path, PathBuf};

const UXPLAY_SOURCES: &[&str] = &[
    "airplay_video.c", "byteutils.c", "compat.c", "crypto.c", "dnssd.c",
    "fairplay_playfair.c", "http_request.c", "http_response.c", "httpd.c",
    "logger.c", "mirror_buffer.c", "netutils.c", "pairing.c", "raop.c",
    "raop_buffer.c", "raop_ntp.c", "raop_rtp.c", "raop_rtp_mirror.c", "srp.c",
    "utils.c",
];

const PLIST_SOURCES: &[&str] = &[
    "src/base64.c", "src/bplist.c", "src/bytearray.c", "src/hashtable.c",
    "src/jplist.c", "src/jsmn.c", "src/oplist.c", "src/out-default.c",
    "src/out-limd.c", "src/out-plutil.c", "src/plist.c", "src/ptrarray.c",
    "src/time64.c", "src/xplist.c", "libcnary/cnary.c", "libcnary/node.c",
    "libcnary/node_list.c",
];

fn main() {
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let vendor = root.join("vendor");
    let ux = vendor.join("uxplay");
    let plist = vendor.join("libplist");
    let windows = env::var("CARGO_CFG_TARGET_OS").unwrap() == "windows";
    let openssl_inc = openssl_include(windows);

    println!("cargo:rerun-if-changed=vendor");
    println!("cargo:rerun-if-changed=shim");
    println!("cargo:rerun-if-env-changed=OPENSSL_DIR");

    // libplist
    let mut b = cc::Build::new();
    b.files(PLIST_SOURCES.iter().map(|s| plist.join(s)))
        .include(plist.join("include"))
        .include(plist.join("libcnary/include"))
        .include(plist.join("src"))
        .include(&plist)
        .define("HAVE_CONFIG_H", "1")
        .warnings(false);
    msvc_quiet(&mut b, windows);
    b.compile("plist");

    // pthreads-win32 (static) on Windows only
    let pthreads = vendor.join("pthreads");
    if windows {
        let mut b = cc::Build::new();
        b.file(pthreads.join("pthread.c"))
            .include(&pthreads)
            .define("PTW32_STATIC_LIB", None)
            .define("__CLEANUP_C", None)
            .define("HAVE_CONFIG_H", None)
            .warnings(false);
        msvc_quiet(&mut b, windows);
        b.compile("pthreads");
    }

    // UxPlay lib + playfair + llhttp + our shim
    let mut b = cc::Build::new();
    b.files(UXPLAY_SOURCES.iter().map(|s| ux.join(s)))
        .files(c_files(&ux.join("playfair")))
        .files(c_files(&ux.join("llhttp")))
        .file(root.join("shim/mirror_shim.c"))
        .include(&ux)
        .include(ux.join("playfair"))
        .include(ux.join("llhttp"))
        .include(plist.join("include"))
        .include(root.join("shim"))
        .define("LIBPLIST_STATIC", None)
        .define("PLIST_210", None)
        .define("PLIST_230", None)
        .define("NOHOLD", None)
        .define("OPENSSL_API_COMPAT", "0x10101000L")
        .warnings(false);
    if let Some(inc) = &openssl_inc {
        b.include(inc);
    }
    if windows {
        b.include(&pthreads)
            .define("WIN32", None)
            .define("WIN32_LEAN_AND_MEAN", None)
            .define("PTW32_STATIC_LIB", None)
            .define("_CRT_SECURE_NO_WARNINGS", None)
            .define("_CRT_NONSTDC_NO_DEPRECATE", None);
    }
    msvc_quiet(&mut b, windows);
    b.compile("airplay");

    build_audio_decoder(&root, windows);
    link_system(windows);
}

/// FFmpeg-based AirPlay audio decoder (ported from the OBS plugin).
/// FFMPEG_DIR wins; on Windows default to src-tauri/deps/ffmpeg from scripts/fetch-deps.sh.
fn build_audio_decoder(root: &Path, windows: bool) {
    println!("cargo:rerun-if-env-changed=FFMPEG_DIR");
    let dir = env::var_os("FFMPEG_DIR")
        .map(PathBuf::from)
        .or_else(|| windows.then(|| root.join("../../deps/ffmpeg")));
    let mut b = cc::Build::new();
    b.file(root.join("shim/audio_decoder.c")).include(root.join("shim")).warnings(false);
    if let Some(dir) = &dir {
        assert!(
            dir.join("include/libavcodec/avcodec.h").exists(),
            "FFmpeg SDK not found at {} (run scripts/fetch-deps.sh or set FFMPEG_DIR)",
            dir.display()
        );
        b.include(dir.join("include"));
        println!("cargo:rustc-link-search=native={}", dir.join("lib").display());
        if windows {
            copy_runtime_dlls(&dir.join("bin"));
        }
    }
    msvc_quiet(&mut b, windows);
    b.compile("airplay_audio");
    for l in ["avcodec", "avutil", "swresample"] {
        println!("cargo:rustc-link-lib={l}");
    }
}

/// Put the FFmpeg DLLs next to the dev executable so `tauri dev` / `cargo test` run.
fn copy_runtime_dlls(bin: &Path) {
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let Some(profile_dir) = out.ancestors().nth(3) else { return };
    for dll in ["avcodec-61.dll", "avutil-59.dll", "swresample-5.dll"] {
        let src = bin.join(dll);
        for dst_dir in [profile_dir.to_path_buf(), profile_dir.join("deps")] {
            let dst = dst_dir.join(dll);
            if !dst.exists() {
                let _ = std::fs::copy(&src, &dst);
            }
        }
    }
}

fn c_files(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "c"))
        .collect();
    v.sort();
    v
}

fn msvc_quiet(b: &mut cc::Build, windows: bool) {
    if windows {
        for w in ["/wd4244", "/wd4267", "/wd4996", "/wd4018", "/wd4146", "/wd4005", "/wd4133", "/wd4047", "/wd4024", "/wd4789"] {
            b.flag_if_supported(w);
        }
    }
}

/// OPENSSL_DIR wins; on Windows fall back to scoop's / the official installer's location.
fn openssl_include(windows: bool) -> Option<PathBuf> {
    let dir = env::var_os("OPENSSL_DIR").map(PathBuf::from).or_else(|| {
        if !windows {
            return None;
        }
        let candidates = [
            env::var_os("USERPROFILE").map(|h| PathBuf::from(h).join("scoop/apps/openssl/current")),
            Some(PathBuf::from("C:/Program Files/OpenSSL-Win64")),
            Some(PathBuf::from("C:/Program Files/OpenSSL")),
        ];
        candidates.into_iter().flatten().find(|p| p.join("include/openssl/ssl.h").exists())
    })?;
    // prefer the /MD static build so it matches Rust's dynamic CRT (avoids LIBCMT conflicts)
    let lib = dir.join("lib");
    let md = lib.join("VC/x64/MD");
    let search = if md.join("libcrypto_static.lib").exists() { md } else { lib };
    println!("cargo:rustc-link-search=native={}", search.display());
    Some(dir.join("include"))
}

fn link_system(windows: bool) {
    if windows {
        // static libcrypto avoids shipping libcrypto-*.dll
        println!("cargo:rustc-link-lib=static=libcrypto_static");
        for l in ["ws2_32", "iphlpapi", "crypt32", "advapi32", "user32", "bcrypt"] {
            println!("cargo:rustc-link-lib={l}");
        }
    } else {
        println!("cargo:rustc-link-lib=crypto");
        if env::var("CARGO_CFG_TARGET_OS").unwrap() == "linux" {
            println!("cargo:rustc-link-lib=dns_sd"); // avahi-compat-libdns_sd
        }
        println!("cargo:rustc-link-lib=pthread");
    }
}
