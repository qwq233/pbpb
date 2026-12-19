use std::{env, path::PathBuf, process::Command};

fn main() {
    for file in [
        "package.json",
        "pnpm-lock.yaml",
        "index.html",
        "src",
        "tsconfig.json",
        "vite.config.ts",
    ] {
        println!("cargo:rerun-if-changed=web/{file}");
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("web");
    for args in [
        &["install", "--frozen-lockfile"][..],
        &[
            "run",
            "build",
            "--outDir",
            out.to_str().unwrap(),
            "--emptyOutDir",
        ][..],
    ] {
        let status = Command::new("pnpm")
            .current_dir("web")
            .args(args)
            .status()
            .expect("pnpm is required to build web/");
        assert!(status.success(), "pnpm {args:?} failed");
    }
}
