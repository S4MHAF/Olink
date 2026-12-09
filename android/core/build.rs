fn main() {
    // Leaves the desktop-only services out of the shared `scp` module.
    println!("cargo:rustc-cfg=olink_core");
}
