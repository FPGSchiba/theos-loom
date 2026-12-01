//! Writing JSON Schemas to files: one writer for every `schemas` command.

use std::path::{Path, PathBuf};

use schemars::Schema;

/// Writes every `(name, schema)` as `<name><suffix>` into `dir` (pretty JSON, LF, trailing
/// newline) and returns the paths written.
///
/// # Errors
/// Fails when a schema can't be serialized or `dir` can't be written.
pub fn write_schemas(
    dir: &Path,
    schemas: &[(&str, Schema)],
    suffix: &str,
) -> std::io::Result<Vec<PathBuf>> {
    let mut written = Vec::new();
    for (name, schema) in schemas {
        let mut text = serde_json::to_string_pretty(schema).map_err(std::io::Error::other)?;
        text.push('\n');
        let path = dir.join(format!("{name}{suffix}"));
        std::fs::write(&path, text)?;
        written.push(path);
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_one_file_per_schema_with_the_suffix() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let schemas = [("a", schemars::schema_for!(u32))];
        let paths = write_schemas(dir.path(), &schemas, ".x.json")?;
        assert_eq!(paths, [dir.path().join("a.x.json")]);
        assert!(std::fs::read_to_string(&paths[0])?.ends_with("}\n"));
        Ok(())
    }
}
