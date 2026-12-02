//! Regenerate the frontend contract from the application's actual Specta builder.
use std::path::PathBuf;

fn main() {
    let target = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../ui/src/lib/bindings.ts");
    nicedb_app::builder()
        .export(
            specta_typescript::Typescript::default().header("// @ts-nocheck"),
            target,
        )
        .expect("export TypeScript bindings");
}
