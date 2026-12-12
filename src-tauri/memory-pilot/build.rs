fn main() {
    println!("cargo:rerun-if-env-changed=LU_SQLCIPHER_LIB_DIR");
    println!("cargo:rerun-if-env-changed=LU_OPENSSL_LIB_DIR");
    if std::env::var_os("CARGO_FEATURE_ENCRYPTED_STORAGE").is_some() {
        use std::os::windows::fs::MetadataExt;
        let manifest=std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("manifest root"));
        let workspace=manifest.ancestors().nth(3).expect("isolated workspace structure");
        let allowed=workspace.join("phase-8b-profile/dependencies").canonicalize().expect("isolated dependencies unavailable");
        for (key,leaf) in [("LU_SQLCIPHER_LIB_DIR","sqlcipher-4.20.0-openssl-3.5.10-namespaced"), ("LU_OPENSSL_LIB_DIR","openssl-3.5.10-md")] {
            let value = std::env::var_os(key).expect("verified isolated native dependency path required");
            let p = std::path::PathBuf::from(value);
            assert!(p.is_absolute() && !p.components().any(|c|matches!(c,std::path::Component::ParentDir|std::path::Component::CurDir)), "isolated dependency path required");
            for ancestor in p.ancestors(){
                let m=std::fs::symlink_metadata(ancestor).expect("dependency ancestor unavailable");
                assert_eq!(m.file_attributes()&0x400,0,"indirect dependency path denied");
            }
            let p=p.canonicalize().expect("native dependency path unavailable");
            assert_eq!(p,allowed.join(leaf),"native library must resolve to the exact isolated verified build directory");
            println!("cargo:rustc-link-search=native={}", p.display());
        }
        println!("cargo:rustc-link-lib=static=sqlcipher");
        println!("cargo:rustc-link-lib=static=libcrypto");
        for lib in ["crypt32", "bcrypt", "ws2_32", "advapi32", "user32", "gdi32"] { println!("cargo:rustc-link-lib={lib}"); }
    }
    if std::env::var_os("CARGO_FEATURE_PILOT_IPC").is_some() {
        let source = "src/production_runtime/worker_launch.c";
        let dir = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
        println!("cargo:rerun-if-changed={source}");
        let object = dir.join("worker_launch.obj");
        let compiled = std::process::Command::new("cl.exe").args(["/nologo","/c","/W4","/WX","/O2","/MD"])
            .arg(format!("/Fo{}",object.display())).arg(source).status().expect("MSVC compiler required");
        assert!(compiled.success(), "worker launcher compile failed");
        let archived = std::process::Command::new("lib.exe").arg("/nologo")
            .arg(format!("/OUT:{}",dir.join("lu_isolated_worker.lib").display())).arg(object)
            .status().expect("MSVC librarian required");
        assert!(archived.success(), "worker launcher archive failed");
        println!("cargo:rustc-link-search=native={}",dir.display());
        println!("cargo:rustc-link-lib=static=lu_isolated_worker");
        for library in ["userenv","ole32","uuid"] { println!("cargo:rustc-link-lib={library}"); }
    }
    if std::env::var_os("CARGO_FEATURE_DESKTOP_PILOT").is_some() {
        tauri_build::build()
    }
}
