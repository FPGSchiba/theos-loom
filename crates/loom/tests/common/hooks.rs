//! Git hooks for tests.

use std::fs;
use std::path::Path;

use crate::common::TestError;

/// Writes `script` as the hook `name` in the hooks directory `hooks`: LF endings, executable.
pub fn write_hook(hooks: &Path, name: &str, script: &str) -> Result<(), TestError> {
    fs::create_dir_all(hooks)?;
    let file = hooks.join(name);
    fs::write(&file, script.replace("\r\n", "\n"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&file, fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}
