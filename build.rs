fn main() {
    let windows = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows");
    let file = if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        "ui/main.slint"
    } else {
        "ui/tray.slint"
    };
    let config = slint_build::CompilerConfiguration::new()
        .with_style("fluent-dark".into())
        .embed_resources(slint_build::EmbedResourcesKind::EmbedFiles);
    if windows {
        // Made from sotto.rc, next to it, with `llvm-rc /FO sotto.res sotto.rc`
        let resources = std::path::absolute("packaging/windows/sotto.res").expect("a path");
        println!("cargo:rustc-link-arg-bins={}", resources.display());
        println!("cargo:rerun-if-changed={}", resources.display());
    }
    slint_build::compile_with_config(file, config).expect("the interface compiles");
}
