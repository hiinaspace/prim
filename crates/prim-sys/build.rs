// A second line of defence for the test-only `mutant-*` features (the first is the
// `compile_error!` in lib.rs, which keys on debug assertions). A build with any of them on
// must be an unoptimised dev/test build; a release-like profile with debug assertions switched
// on would get past the first check but not this one.
fn main() {
    let mutant = std::env::vars().any(|(k, _)| k.starts_with("CARGO_FEATURE_MUTANT_"));
    let profile = std::env::var("PROFILE").unwrap_or_default();
    let opt = std::env::var("OPT_LEVEL").unwrap_or_default();
    if mutant && (profile == "release" || opt != "0") {
        panic!("a mutant-* feature of prim-sys is on in an optimised or release build (profile {profile}, opt-level {opt}); these features are for unoptimised test builds only");
    }
    println!("cargo:rerun-if-changed=build.rs");
}
