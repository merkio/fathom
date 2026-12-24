//! Storage backed by a folder: a local directory, or an SMB/NFS share that the operating system
//! has mounted.
//!
//! Fathom does not speak SMB or NFS itself. Mount the share with your OS (`mount -t cifs`,
//! `mount -t nfs`, Finder's Connect to Server, a mapped drive on Windows) and point `path` at the
//! mount point; the `smb` and `nfs` kinds then check that the share is really mounted before
//! writing, so a missing mount is an error and not a stray local folder.
//!
//! A file is written under a temporary name (`.fathom-partial-…`) next to its destination and
//! renamed, without replacing anything, when it is complete. Only a process that is killed can
//! leave such a temporary file.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use ports::storage::{file_segments, folder_segments};
use ports::{
    FileReader, FileStorage, FileStorageConfig, FileStorageError, FileStorageFactory, FileWriter,
    Listing, StoredFile,
};
use tempfile::NamedTempFile;

/// Names Fathom uses for its own temporary files; they are never listed.
const OWN_PREFIX: &str = ".fathom-";
const PARTIAL_PREFIX: &str = ".fathom-partial-";
const READ_CHUNK: usize = 256 * 1024;
/// A listing gives up after looking at this many entries.
const MAX_VISITED: usize = 500_000;

/// A folder on disk.
#[derive(Debug, Clone)]
pub struct FolderStorage {
    kind: &'static str,
    root: PathBuf,
    /// The share must be mounted: the folder has to exist already (it is never created).
    must_exist: bool,
}

fn io_error(e: &io::Error, what: &str) -> FileStorageError {
    match e.kind() {
        io::ErrorKind::PermissionDenied => FileStorageError::Denied(format!("{what}: {e}")),
        io::ErrorKind::NotFound => FileStorageError::Unreachable(format!("{what}: {e}")),
        _ => FileStorageError::Other(format!("{what}: {e}")),
    }
}

fn outside(path: &str) -> FileStorageError {
    FileStorageError::Invalid(format!("`{path}` leads outside the destination."))
}

/// Refuses segments that the file system would not treat as a plain name (`C:`, `a\..\b` on
/// Windows).
fn plain(path: &str, segments: &[&str]) -> Result<(), FileStorageError> {
    let ok = segments.iter().all(|s| {
        let mut parts = Path::new(s).components();
        matches!(parts.next(), Some(Component::Normal(_))) && parts.next().is_none()
    });
    if ok {
        Ok(())
    } else {
        Err(FileStorageError::Invalid(format!(
            "`{path}` is not a valid path inside the destination."
        )))
    }
}

/// Folders created for one file, removed again (when still empty) unless the file is kept.
#[derive(Debug, Default)]
struct CreatedFolders(Vec<PathBuf>);

impl CreatedFolders {
    fn keep(&mut self) {
        self.0.clear();
    }
}

impl Drop for CreatedFolders {
    fn drop(&mut self) {
        for folder in self.0.iter().rev() {
            // Fails when something else is in it by now, which is right.
            let _ = fs::remove_dir(folder);
        }
    }
}

impl FolderStorage {
    pub fn new(kind: &'static str, root: PathBuf, must_exist: bool) -> Self {
        Self {
            kind,
            root,
            must_exist,
        }
    }

    fn check_root(&self) -> Result<(), FileStorageError> {
        if self.must_exist && !self.root.is_dir() {
            return Err(FileStorageError::Unreachable(format!(
                "`{}` does not exist. Is the share mounted?",
                self.root.display()
            )));
        }
        Ok(())
    }

    fn canonical_root(&self) -> Result<PathBuf, FileStorageError> {
        self.root
            .canonicalize()
            .map_err(|e| io_error(&e, "resolving the destination folder"))
    }

    /// Walks down from the root one folder at a time, so that a symlink can never lead a read or
    /// a new folder outside. `None`: a folder is missing and `create` was not asked for.
    fn walk(
        &self,
        root: &Path,
        path: &str,
        folders: &[&str],
        mut create: Option<&mut CreatedFolders>,
    ) -> Result<Option<PathBuf>, FileStorageError> {
        let mut current = root.to_path_buf();
        for folder in folders {
            let next = current.join(folder);
            match fs::symlink_metadata(&next) {
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    let Some(created) = create.as_deref_mut() else {
                        return Ok(None);
                    };
                    match fs::create_dir(&next) {
                        Ok(()) => created.0.push(next.clone()),
                        // Another writer was quicker; it is checked below like any folder.
                        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                        Err(e) => return Err(io_error(&e, "creating the folder")),
                    }
                }
                Err(e) => return Err(io_error(&e, "reading the folder")),
            }
            current = next
                .canonicalize()
                .map_err(|e| io_error(&e, "resolving the folder"))?;
            if !current.starts_with(root) {
                return Err(outside(path));
            }
            if !current.is_dir() {
                return Err(FileStorageError::Invalid(format!(
                    "`{folder}` is a file, not a folder."
                )));
            }
        }
        Ok(Some(current))
    }

    /// An existing file inside the root.
    fn existing(&self, path: &str) -> Result<PathBuf, FileStorageError> {
        let segments = file_segments(path)?;
        plain(path, &segments)?;
        self.check_root()?;
        let missing = || FileStorageError::NotFound(path.to_owned());
        if !self.root.is_dir() {
            return Err(missing());
        }
        let root = self.canonical_root()?;
        let (name, folders) = segments.split_last().ok_or_else(missing)?;
        let folder = self.walk(&root, path, folders, None)?.ok_or_else(missing)?;
        let file = folder.join(name);
        let resolved = file.canonicalize().map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => missing(),
            _ => io_error(&e, "resolving the file"),
        })?;
        if !resolved.starts_with(&root) {
            return Err(outside(path));
        }
        if !resolved.is_file() {
            return Err(missing());
        }
        Ok(file)
    }

    fn create_blocking(&self, path: &str) -> Result<FolderWriter, FileStorageError> {
        let segments = file_segments(path)?;
        plain(path, &segments)?;
        self.check_root()?;
        fs::create_dir_all(&self.root).map_err(|e| io_error(&e, "creating the folder"))?;
        let root = self.canonical_root()?;
        let (name, folders) = segments.split_last().ok_or_else(|| outside(path))?;
        let mut created = CreatedFolders::default();
        let folder = self
            .walk(&root, path, folders, Some(&mut created))?
            .ok_or_else(|| outside(path))?;
        let target = folder.join(name);
        let mut shown = self.root.clone();
        shown.extend(&segments);
        let shown = shown.display().to_string();
        if fs::symlink_metadata(&target).is_ok() {
            return Err(FileStorageError::AlreadyExists(shown));
        }
        let mut builder = tempfile::Builder::new();
        builder.prefix(PARTIAL_PREFIX);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // Like any new file: what the user's umask allows (temporary files default to 0600).
            builder.permissions(fs::Permissions::from_mode(0o666));
        }
        let file = builder
            .tempfile_in(&folder)
            .map_err(|e| io_error(&e, "creating the file"))?;
        Ok(FolderWriter {
            storage: self.clone(),
            file: Some(file),
            created,
            target,
            shown,
        })
    }

    fn test_blocking(&self) -> Result<(), FileStorageError> {
        self.check_root()?;
        fs::create_dir_all(&self.root).map_err(|e| io_error(&e, "creating the folder"))?;
        let probe = tempfile::Builder::new()
            .prefix(".fathom-write-test-")
            .tempfile_in(&self.root)
            .map_err(|e| io_error(&e, "writing to the folder"))?;
        probe.close().map_err(|e| io_error(&e, "cleaning up"))
    }

    fn list_blocking(&self, folder: &str, limit: usize) -> Result<Listing, FileStorageError> {
        let segments = folder_segments(folder)?;
        plain(folder, &segments)?;
        self.check_root()?;
        let mut listing = Listing::default();
        if !self.root.is_dir() {
            return Ok(listing);
        }
        let root = self.canonical_root()?;
        let Some(start) = self.walk(&root, folder, &segments, None)? else {
            return Ok(listing);
        };
        let prefix: String = segments.iter().map(|s| format!("{s}/")).collect();
        let mut pending = vec![(start, prefix)];
        let mut visited = 0;
        while let Some((dir, prefix)) = pending.pop() {
            let entries = match fs::read_dir(&dir) {
                Ok(entries) => entries,
                // A folder the user may not read is left out, not a failure of the whole list.
                Err(_) if !prefix.is_empty() => continue,
                Err(e) => return Err(io_error(&e, "listing the folder")),
            };
            let mut entries: Vec<_> = entries.flatten().collect();
            entries.sort_by_key(fs::DirEntry::file_name);
            for entry in entries {
                visited += 1;
                if visited > MAX_VISITED {
                    listing.truncated = true;
                    pending.clear();
                    break;
                }
                let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if name.starts_with(OWN_PREFIX) {
                    continue;
                }
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                if kind.is_dir() {
                    // Symlinked folders are not followed (they could form a loop).
                    pending.push((entry.path(), format!("{prefix}{name}/")));
                    continue;
                }
                if kind.is_symlink()
                    && !entry
                        .path()
                        .canonicalize()
                        .is_ok_and(|p| p.starts_with(&root))
                {
                    continue;
                }
                let Ok(meta) = fs::metadata(entry.path()) else {
                    continue;
                };
                if !meta.is_file() {
                    continue;
                }
                if listing.files.len() == limit {
                    listing.truncated = true;
                    pending.clear();
                    break;
                }
                listing.files.push(StoredFile {
                    path: format!("{prefix}{name}"),
                    size: meta.len(),
                    modified: meta.modified().ok(),
                });
            }
        }
        listing.files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(listing)
    }
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, FileStorageError> + Send + 'static,
) -> Result<T, FileStorageError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| FileStorageError::Other(e.to_string()))?
}

/// A file being written under its temporary name. Dropping it removes the temporary file and
/// the folders created for it.
struct FolderWriter {
    storage: FolderStorage,
    /// `None` while a write is running, or after one failed.
    file: Option<NamedTempFile>,
    // Declared after `file`: the temporary file goes first, then its folders.
    created: CreatedFolders,
    target: PathBuf,
    shown: String,
}

fn interrupted() -> FileStorageError {
    FileStorageError::Other("the file was abandoned after a failed write".into())
}

#[async_trait]
impl FileWriter for FolderWriter {
    async fn write(&mut self, data: &[u8]) -> Result<(), FileStorageError> {
        let mut file = self.file.take().ok_or_else(interrupted)?;
        let data = data.to_vec();
        let file = blocking(move || {
            file.write_all(&data)
                .map_err(|e| io_error(&e, "writing the file"))?;
            Ok(file)
        })
        .await?;
        self.file = Some(file);
        Ok(())
    }

    async fn finish(mut self: Box<Self>) -> Result<String, FileStorageError> {
        let file = self.file.take().ok_or_else(interrupted)?;
        let storage = self.storage.clone();
        let target = self.target.clone();
        let shown = self.shown.clone();
        blocking(move || {
            // Network shares report a full disk or a lost connection here at the latest.
            file.as_file()
                .sync_all()
                .map_err(|e| io_error(&e, "writing the file"))?;
            storage.check_root()?;
            file.persist_noclobber(&target)
                .map_err(|e| match e.error.kind() {
                    io::ErrorKind::AlreadyExists => FileStorageError::AlreadyExists(shown.clone()),
                    _ => io_error(&e.error, "naming the file"),
                })?;
            Ok(())
        })
        .await?;
        self.created.keep();
        Ok(self.shown.clone())
    }

    async fn abort(self: Box<Self>) -> Result<(), FileStorageError> {
        blocking(move || {
            drop(self);
            Ok(())
        })
        .await
    }
}

struct FolderReader(Option<File>);

#[async_trait]
impl FileReader for FolderReader {
    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, FileStorageError> {
        let Some(mut file) = self.0.take() else {
            return Ok(None);
        };
        let (file, chunk) = blocking(move || {
            let mut chunk = vec![0; READ_CHUNK];
            let n = file
                .read(&mut chunk)
                .map_err(|e| io_error(&e, "reading the file"))?;
            chunk.truncate(n);
            Ok((file, chunk))
        })
        .await?;
        if chunk.is_empty() {
            return Ok(None);
        }
        self.0 = Some(file);
        Ok(Some(chunk))
    }
}

#[async_trait]
impl FileStorage for FolderStorage {
    fn kind(&self) -> &'static str {
        self.kind
    }

    fn describe(&self) -> String {
        self.root.display().to_string()
    }

    async fn test(&self) -> Result<(), FileStorageError> {
        let this = self.clone();
        blocking(move || this.test_blocking()).await
    }

    async fn create(&self, path: &str) -> Result<Box<dyn FileWriter>, FileStorageError> {
        let this = self.clone();
        let path = path.to_owned();
        let writer = blocking(move || this.create_blocking(&path)).await?;
        Ok(Box::new(writer))
    }

    async fn open(&self, path: &str) -> Result<Box<dyn FileReader>, FileStorageError> {
        let this = self.clone();
        let path = path.to_owned();
        let file = blocking(move || {
            let file = this.existing(&path)?;
            File::open(file).map_err(|e| io_error(&e, "opening the file"))
        })
        .await?;
        Ok(Box::new(FolderReader(Some(file))))
    }

    async fn list(&self, folder: &str, limit: usize) -> Result<Listing, FileStorageError> {
        let this = self.clone();
        let folder = folder.to_owned();
        blocking(move || this.list_blocking(&folder, limit)).await
    }

    async fn delete(&self, path: &str) -> Result<(), FileStorageError> {
        let this = self.clone();
        let path = path.to_owned();
        blocking(move || {
            let file = this.existing(&path)?;
            fs::remove_file(file).map_err(|e| io_error(&e, "deleting the file"))
        })
        .await
    }
}

/// Builds folder storages. `local` creates the folder when needed; `smb` and `nfs` require it
/// to exist (the mount point). Settings: `path` (or `mount_path`).
pub struct FolderFactory {
    kind: &'static str,
    must_exist: bool,
}

impl FolderFactory {
    pub fn local() -> Self {
        Self {
            kind: "local",
            must_exist: false,
        }
    }

    pub fn smb() -> Self {
        Self {
            kind: "smb",
            must_exist: true,
        }
    }

    pub fn nfs() -> Self {
        Self {
            kind: "nfs",
            must_exist: true,
        }
    }
}

impl FileStorageFactory for FolderFactory {
    fn kind(&self) -> &'static str {
        self.kind
    }

    fn create(&self, config: &FileStorageConfig) -> Result<Arc<dyn FileStorage>, FileStorageError> {
        let path = config
            .settings
            .get("path")
            .or_else(|| config.settings.get("mount_path"))
            .map(|p| p.trim())
            .filter(|p| !p.is_empty())
            .ok_or_else(|| {
                FileStorageError::Invalid(format!(
                    "`{}`: set `path` to the folder{}.",
                    config.name,
                    if self.must_exist {
                        " where the share is mounted"
                    } else {
                        ""
                    }
                ))
            })?;
        Ok(Arc::new(FolderStorage::new(
            self.kind,
            PathBuf::from(path),
            self.must_exist,
        )))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use ports::storage::write_file;

    use super::*;

    fn folder(dir: &Path, must_exist: bool) -> FolderStorage {
        FolderStorage::new("local", dir.to_path_buf(), must_exist)
    }

    async fn put(d: &FolderStorage, path: &str, data: &[u8]) -> Result<String, FileStorageError> {
        write_file(d, path, data).await
    }

    #[tokio::test]
    async fn files_are_written_under_the_root_creating_folders() {
        let dir = tempfile::tempdir().unwrap();
        let d = folder(dir.path(), false);
        let at = put(&d, "exports/2026/customers.csv", b"id\n1\n")
            .await
            .unwrap();
        assert_eq!(std::fs::read(&at).unwrap(), b"id\n1\n");
        assert!(at.starts_with(dir.path().to_str().unwrap()));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_new_file_gets_the_usual_permissions_not_those_of_a_temporary_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let at = put(&folder(dir.path(), false), "a.csv", b"x")
            .await
            .unwrap();
        let reference = dir.path().join("reference");
        std::fs::write(&reference, b"x").unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode();
        assert_eq!(mode(Path::new(&at)), mode(&reference));
    }

    #[tokio::test]
    async fn an_existing_file_is_never_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let d = folder(dir.path(), false);
        put(&d, "a.csv", b"one").await.unwrap();
        let again = put(&d, "a.csv", b"two").await;
        assert!(matches!(again, Err(FileStorageError::AlreadyExists(_))));
        assert_eq!(std::fs::read(dir.path().join("a.csv")).unwrap(), b"one");
    }

    #[tokio::test]
    async fn folders_created_for_an_abandoned_file_are_removed_again() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("kept")).unwrap();
        let d = folder(dir.path(), false);
        let mut writer = d.create("kept/new/deeper/a.csv").await.unwrap();
        writer.write(b"partial").await.unwrap();
        writer.abort().await.unwrap();
        assert!(dir.path().join("kept").is_dir());
        assert!(!dir.path().join("kept/new").exists());
    }

    #[tokio::test]
    async fn paths_cannot_leave_the_root() {
        let dir = tempfile::tempdir().unwrap();
        let d = folder(&dir.path().join("root"), false);
        for bad in [
            "../escape.csv",
            "a/../../escape.csv",
            "/abs.csv",
            "",
            "a/\0b",
            "..",
        ] {
            assert!(put(&d, bad, &[1]).await.is_err(), "{bad:?}");
        }
        assert!(!dir.path().join("escape.csv").exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_symlink_inside_the_root_cannot_lead_outside() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("root");
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret.sql"), b"secret").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();
        std::os::unix::fs::symlink(outside.join("secret.sql"), root.join("alias.sql")).unwrap();
        let d = folder(&root, false);
        let invalid = |r: Result<(), FileStorageError>| {
            assert!(matches!(r, Err(FileStorageError::Invalid(_))), "{r:?}");
        };

        invalid(put(&d, "link/stolen.csv", &[1]).await.map(|_| ()));
        invalid(put(&d, "link/new/stolen.csv", &[1]).await.map(|_| ()));
        invalid(d.open("link/secret.sql").await.map(|_| ()));
        invalid(d.open("alias.sql").await.map(|_| ()));
        invalid(d.delete("link/secret.sql").await);
        invalid(d.delete("alias.sql").await);
        invalid(d.list("link", 10).await.map(|_| ()));
        assert!(d.list("", 10).await.unwrap().files.is_empty());

        assert!(!outside.join("stolen.csv").exists());
        assert!(!outside.join("new").exists());
        assert!(outside.join("secret.sql").exists());
    }

    #[tokio::test]
    async fn mounted_kinds_refuse_a_missing_mount_point_and_never_create_it() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("not-mounted");
        let d = FolderStorage::new("smb", missing.clone(), true);
        let r = put(&d, "a.csv", &[1]).await;
        assert!(matches!(r, Err(FileStorageError::Unreachable(m)) if m.contains("mounted")));
        assert!(d.test().await.is_err());
        assert!(d.list("", 10).await.is_err());
        assert!(
            !missing.exists(),
            "a missing share must not turn into a local folder"
        );
    }

    #[tokio::test]
    async fn a_share_unmounted_during_a_write_is_reported_and_keeps_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("mount");
        std::fs::create_dir(&root).unwrap();
        let d = FolderStorage::new("nfs", root.clone(), true);
        let mut writer = d.create("a.csv").await.unwrap();
        writer.write(b"x").await.unwrap();
        std::fs::rename(&root, dir.path().join("gone")).unwrap();
        assert!(matches!(
            writer.finish().await,
            Err(FileStorageError::Unreachable(_))
        ));
        assert!(!root.exists());
    }

    #[tokio::test]
    async fn test_checks_writability_and_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let d = folder(dir.path(), true);
        d.test().await.unwrap();
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn factories_need_a_path_and_accept_mount_path_for_shares() {
        let cfg = |settings: &[(&str, &str)]| FileStorageConfig {
            name: "Team share".into(),
            kind: "smb".into(),
            settings: settings
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect::<BTreeMap<_, _>>(),
            ..FileStorageConfig::default()
        };
        let err = FolderFactory::smb().create(&cfg(&[])).err().unwrap();
        assert!(err.to_string().contains("mounted"), "{err}");
        let d = FolderFactory::smb()
            .create(&cfg(&[("mount_path", "/mnt/team")]))
            .unwrap();
        assert_eq!((d.kind(), d.describe().as_str()), ("smb", "/mnt/team"));
        assert!(
            FolderFactory::local()
                .create(&cfg(&[("path", "  ")]))
                .is_err()
        );
    }
}
