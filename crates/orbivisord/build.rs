//! 웹 UI 빌드 결과(`web/dist`)의 절대 경로를 `ORBIVISOR_WEB_DIST`로 넘긴다. rust-embed는 디버그 빌드에서 이 경로의
//! 파일을 실행 중에 읽는데, `..`가 섞인 경로를 받으면 컴파일 뒤에 생긴 폴더의 파일을 찾지 못한다. redb 판도 넘긴다.

fn main() {
    let manifest = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let workspace = manifest
        .parent()
        .and_then(|crates| crates.parent())
        .expect("opld lives at crates/orbivisord in the workspace");
    println!(
        "cargo:rustc-env=ORBIVISOR_WEB_DIST={}",
        workspace.join("web/dist").display()
    );
    // 구성 요소 판(계획 143-5): 이 빌드가 쓴 redb 판을 `Cargo.lock`에서 읽어 `ORBIVISOR_REDB_VERSION`으로 넘긴다.
    let lock = std::fs::read_to_string(workspace.join("Cargo.lock")).expect("Cargo.lock");
    let redb = lock
        .split("[[package]]")
        .find(|p| p.lines().any(|l| l.trim() == "name = \"redb\""))
        .and_then(|p| {
            p.lines()
                .find_map(|l| l.trim().strip_prefix("version = \""))
        })
        .and_then(|v| v.strip_suffix('"'))
        .expect("redb in Cargo.lock");
    println!("cargo:rustc-env=ORBIVISOR_REDB_VERSION={redb}");
    println!("cargo:rerun-if-changed=build.rs");
    println!(
        "cargo:rerun-if-changed={}",
        workspace.join("Cargo.lock").display()
    );
}
