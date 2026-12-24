//! SQL scripts kept on a storage: saving the editor's text as a `.sql` file, browsing for such
//! files, opening one and deleting one. Opening a script only reads it; nothing here runs SQL.

use crate::error::UseCaseError;
use crate::ports::storage::write_file;
use crate::ports::{FileStorage, FileStorageError, Listing};
use crate::usecases::export::file_path;

/// The largest script that is opened in the editor.
pub const MAX_SCRIPT_BYTES: usize = 1024 * 1024;
/// How many files of a storage are looked through when browsing for scripts.
const MAX_BROWSED: usize = 100_000;

fn is_script(path: &str) -> bool {
    path.len() > 4
        && path
            .get(path.len() - 4..)
            .is_some_and(|e| e.eq_ignore_ascii_case(".sql"))
}

fn require_script(path: &str) -> Result<(), UseCaseError> {
    if is_script(path) {
        Ok(())
    } else {
        Err(UseCaseError::Blocked(format!(
            "`{path}` is not a `.sql` file."
        )))
    }
}

/// The path a script is saved at: `folder/name.sql`.
pub fn script_path(folder: &str, name: &str) -> Result<String, FileStorageError> {
    file_path(folder, name, "script", |name| {
        if is_script(name) {
            name.to_owned()
        } else {
            format!("{name}.sql")
        }
    })
}

pub struct Scripts;

impl Scripts {
    /// Writes a new file (an existing one is never overwritten) and returns where it is.
    pub async fn save(
        &self,
        storage: &dyn FileStorage,
        folder: &str,
        name: &str,
        text: &str,
    ) -> Result<String, UseCaseError> {
        if text.trim().is_empty() {
            return Err(UseCaseError::Blocked("There is no SQL to save.".into()));
        }
        // What cannot be opened again is not saved either.
        if text.len() > MAX_SCRIPT_BYTES {
            return Err(too_large("The text", text.len() as u64));
        }
        Ok(write_file(storage, &script_path(folder, name)?, text.as_bytes()).await?)
    }

    /// The `.sql` files of the storage, ordered by path.
    pub async fn list(&self, storage: &dyn FileStorage) -> Result<Listing, UseCaseError> {
        let mut listing = storage.list("", MAX_BROWSED).await?;
        listing.files.retain(|f| is_script(&f.path));
        Ok(listing)
    }

    /// The text of a script.
    pub async fn open(
        &self,
        storage: &dyn FileStorage,
        path: &str,
    ) -> Result<String, UseCaseError> {
        require_script(path)?;
        let mut reader = storage.open(path).await?;
        let mut data = Vec::new();
        while let Some(chunk) = reader.next_chunk().await? {
            data.extend(chunk);
            // Stop reading, whatever size the file really has.
            if data.len() > MAX_SCRIPT_BYTES {
                return Err(too_large(&format!("`{path}`"), data.len() as u64));
            }
        }
        let text = String::from_utf8(data).map_err(|_| {
            UseCaseError::Blocked(format!("`{path}` is not text in UTF-8 encoding."))
        })?;
        Ok(text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned())
    }

    /// Deletes a script. Callers ask the user first.
    pub async fn delete(&self, storage: &dyn FileStorage, path: &str) -> Result<(), UseCaseError> {
        require_script(path)?;
        Ok(storage.delete(path).await?)
    }
}

fn too_large(what: &str, bytes: u64) -> UseCaseError {
    UseCaseError::Blocked(format!(
        "{what} is larger than the {} KiB a script may have to be opened in the editor \
         (at least {} KiB).",
        MAX_SCRIPT_BYTES / 1024,
        bytes / 1024
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_are_always_sql_files() {
        assert_eq!(script_path("", "report").unwrap(), "report.sql");
        assert_eq!(script_path("a/", "q.SQL").unwrap(), "a/q.SQL");
        assert_eq!(script_path("", "data.csv").unwrap(), "data.csv.sql");
        assert_eq!(script_path("", "").unwrap(), "script.sql");
        assert!(script_path("..", "x").is_err());
        assert!(script_path("", "a/b").is_err());
        assert!(!is_script(".sql") && !is_script("é") && is_script("é.sql"));
    }
}
