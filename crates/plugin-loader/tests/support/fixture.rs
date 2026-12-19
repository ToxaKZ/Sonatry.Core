use std::{
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

pub struct TestLibrary {
    folder: PathBuf,
    pub path: PathBuf,
}

impl TestLibrary {
    pub fn compile(defines: &[&str]) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let folder = std::env::temp_dir().join(format!(
            "sonatry-gain-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&folder).expect("create isolated plugin fixture directory");
        let path = folder.join(format!("libgain{}", std::env::consts::DLL_SUFFIX));
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut compiler = Command::new("cc");
        compiler.args(["-std=c11", "-O2", "-Wall", "-Wextra", "-Werror"]);
        if cfg!(target_os = "macos") {
            compiler.arg("-dynamiclib");
        } else {
            compiler.args(["-shared", "-fPIC"]);
        }
        for define in defines {
            compiler.arg(format!("-D{define}"));
        }
        let output = compiler
            .arg("-I")
            .arg(root.join("crates/plugin-loader/include"))
            .arg(root.join("examples/native-gain/gain.c"))
            .arg("-o")
            .arg(&path)
            .output()
            .expect("run C compiler");
        assert!(
            output.status.success(),
            "C plugin compilation failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        Self { folder, path }
    }
}

impl Drop for TestLibrary {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}
