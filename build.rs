// Rebuild when migrations change so `sqlx::migrate!` re-embeds them even if
// no Rust source changed.
fn main() {
    println!("cargo:rerun-if-changed=migrations");
}
