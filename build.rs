// rust-embed needs web/dist to exist
fn main() {
    println!("cargo::rerun-if-changed=web/dist");
    std::fs::create_dir_all("web/dist").expect("create web/dist");
}
