#![forbid(unsafe_code)]

fn main() {
    // SQLx embeds migrations at compile time. Track new files even with a warm target cache.
    println!("cargo::rerun-if-changed=migrations");
}
