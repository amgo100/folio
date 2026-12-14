//! Links the addon as Node expects a native module to be linked: on macOS,
//! N-API's symbols are left for Node to provide when it loads the addon.

fn main() {
    napi_build::setup();
}
