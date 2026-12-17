//! `maxfs` — create, inspect and modify maxos-fs disk images on the host.
//! Run `cargo run -p maxos-fs --features std --example maxfs -- help`.

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(maxos_fs::host::cli(&args));
}
