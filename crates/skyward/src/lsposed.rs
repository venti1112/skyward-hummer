//! LSPosed's modules: read from its database under `/data/adb/lspd`, and
//! told to serve them or leave them out.

use anyhow::Result;
use skyward_root::lsposed::Lsposed;
use std::path::Path;

const ADB: &str = "/data/adb";

/// The modules LSPosed knows, for the pages to show.
pub fn read() -> Result<Lsposed, String> {
    skyward_root::lsposed::read(Path::new(ADB)).map_err(|e| format!("{e:#}"))
}

/// Serve the module `package`, or leave it out of the next start.
pub fn serve(package: &str, served: bool) -> Result<()> {
    skyward_root::lsposed::set_enabled(Path::new(ADB), package, served)
}

/// Leave every LSPosed module out of the next start.
pub fn disable_all() -> Result<usize> {
    skyward_root::lsposed::disable_all(Path::new(ADB))
}
