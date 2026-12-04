//! Regenerate the frontend contract from the application's actual Specta builder.
use std::path::PathBuf;

fn main() {
    let target = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../ui/src/lib/bindings.ts");
    // Preserve the existing JSON IPC contract: integer counts and revisions
    // are JavaScript numbers in the checked-in bindings. Values above
    // Number.MAX_SAFE_INTEGER are not losslessly represented by this transport.
    // Keep this compatibility setting local to export, not the runtime builder.
    nicedb_app::builder()
        .dangerously_cast_bigints_to_number()
        .export(
            specta_typescript::Typescript::default().header("// @ts-nocheck"),
            target,
        )
        .expect("export TypeScript bindings");
}
