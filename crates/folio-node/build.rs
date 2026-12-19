//! Links the addon as Node expects a native module to be linked: on macOS,
//! N-API's symbols are left for Node to provide when it loads the addon.

fn main() {
    // Only the addon links as a Node module; without the `napi` feature
    // the crate is the host API alone (#1390).
    if std::env::var_os("CARGO_FEATURE_NAPI").is_some() {
        napi_build::setup();
    }
}
