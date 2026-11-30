//! Compiles shaders/*.comp to SPIR-V in OUT_DIR with glslc (`GLSLC`, else from PATH), as vkback's build.rs.
use std::process::Command;

fn main() {
    let out = std::env::var("OUT_DIR").unwrap();
    let glslc = std::env::var("GLSLC").unwrap_or_else(|_| "glslc".into());
    println!("cargo:rerun-if-env-changed=GLSLC");
    println!("cargo:rerun-if-changed=shaders");
    for e in std::fs::read_dir("shaders").unwrap().flatten() {
        let p = e.path();
        if p.extension().is_none_or(|x| x != "comp") {
            continue;
        }
        let spv = std::path::Path::new(&out).join(format!("{}.spv", p.file_stem().unwrap().to_str().unwrap()));
        let o = Command::new(&glslc)
            .arg("--target-env=vulkan1.3")
            .arg(&p)
            .arg("-o")
            .arg(&spv)
            .output()
            .unwrap_or_else(|e| panic!("{glslc} (shaderc, Vulkan SDK) is needed: {e}"));
        assert!(o.status.success(), "{glslc} {}: {}", p.display(), String::from_utf8_lossy(&o.stderr));
    }
}
