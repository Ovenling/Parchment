#[path = "../src/windows_resources.rs"]
mod windows_resources;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=build.rs");
    windows_resources::compile("../packaging/windows")
}
