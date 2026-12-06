//! Storage adapters for catalog replicas.
//!
//! Two adapters ship with the crate:
//!
//! - [`FilesystemAdapter`] resolves and reads host directories. It is confined
//!   to a root, resolves symlinks, and rejects traversal.
//! - [`ObjectStoreAdapter`] resolves S3-style references (a bucket root, a
//!   root prefix, or a full object key) without performing network I/O. Reads,
//!   listings, and stats return [`Error::Unsupported`].
//!
//! Anything else implements [`StorageAdapter`]. Credentials are never part of
//! an adapter; catalog entities reference them by IRI.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use chrono::{DateTime, Utc};
use ontology_core::error::{Error, Result};
use ontology_core::id::Id;

use crate::model::{StorageCapabilities, StorageKind};

/// The kind of object a storage location contains.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ObjectKind {
    /// A regular file.
    File,
    /// A directory or an object-store prefix.
    Directory,
    /// A single cloud object.
    Object,
    /// A cloud prefix.
    Prefix,
}

/// Metadata about one stored object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectMetadata {
    /// Locator as it appears in the catalog.
    pub locator: String,
    /// Canonical URI.
    pub uri: String,
    /// Object kind.
    pub kind: ObjectKind,
    /// Size in bytes, when known.
    pub size: Option<u64>,
    /// Last modification time, when known.
    pub modified: Option<DateTime<Utc>>,
}

/// What a storage adapter can do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageDescriptor {
    /// Provider IRI.
    pub provider: Id,
    /// Storage kind.
    pub kind: StorageKind,
    /// Root as configured.
    pub root: String,
    /// Advertised capabilities.
    pub capabilities: StorageCapabilities,
}

/// Whether a reference names a root or one object.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LocationScope {
    /// A directory, bucket, or prefix.
    Root,
    /// One file or object.
    Object,
}

/// A resolved storage reference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedLocation {
    /// Provider IRI.
    pub provider: Id,
    /// Storage kind.
    pub kind: StorageKind,
    /// Canonical URI.
    pub uri: String,
    /// Bucket, for object storage.
    pub bucket: Option<String>,
    /// Object key or prefix, without a leading slash.
    pub key: Option<String>,
    /// Whether this is a root or a single object.
    pub scope: LocationScope,
    /// Whether the adapter only references the location.
    pub reference_only: bool,
}

/// An adapter that resolves and (optionally) reads catalog replicas.
pub trait StorageAdapter: Send + Sync {
    /// Provider IRI this adapter serves.
    fn provider(&self) -> &Id;

    /// Storage kind.
    fn kind(&self) -> StorageKind;

    /// Describes the adapter configuration.
    fn describe(&self) -> StorageDescriptor;

    /// Resolves a catalog locator to a canonical reference.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Validation`] for a locator outside the adapter root or
    /// a malformed cloud URI.
    fn resolve(&self, locator: &str) -> Result<ResolvedLocation>;

    /// Returns metadata for one stored object.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Unsupported`] for reference-only adapters and
    /// [`Error::Io`] when the object cannot be read.
    fn stat(&self, locator: &str) -> Result<ObjectMetadata>;

    /// Lists a directory, prefix, or object root.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Unsupported`] for reference-only adapters.
    fn list(&self, locator: &str, recursive: bool) -> Result<Vec<ObjectMetadata>>;

    /// Reads an object.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Unsupported`] for reference-only adapters.
    fn read(&self, locator: &str) -> Result<Vec<u8>>;
}

/// A registry of adapters keyed by provider.
#[derive(Default)]
pub struct StorageRegistry {
    adapters: BTreeMap<Id, Arc<dyn StorageAdapter>>,
}

impl StorageRegistry {
    /// Creates an empty registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers an adapter, replacing one with the same provider.
    pub fn insert(&mut self, adapter: Arc<dyn StorageAdapter>) {
        self.adapters.insert(adapter.provider().clone(), adapter);
    }

    /// Returns a registered adapter.
    #[must_use]
    pub fn get(&self, provider: &Id) -> Option<Arc<dyn StorageAdapter>> {
        self.adapters.get(provider).cloned()
    }

    /// Lists registered providers.
    #[must_use]
    pub fn providers(&self) -> Vec<&Id> {
        self.adapters.keys().collect()
    }

    /// Resolves a locator through the named provider.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Unsupported`] when no adapter is registered for the
    /// provider, or propagates the adapter failure.
    pub fn resolve(&self, provider: &Id, locator: &str) -> Result<ResolvedLocation> {
        let Some(adapter) = self.get(provider) else {
            return Err(Error::Unsupported {
                operation: format!("no storage adapter is registered for provider {provider}"),
            });
        };
        adapter.resolve(locator)
    }
}

fn path_uri(path: &Path) -> String {
    format!("file://{}", path.display())
}

fn reject_parent(path: &Path, label: &str) -> Result<()> {
    if path
        .components()
        .any(|component| component == Component::ParentDir)
    {
        return Err(Error::validation(format!(
            "{label} must not contain '..': {}",
            path.display()
        )));
    }
    Ok(())
}

/// A host-directory adapter confined to a canonical root.
pub struct FilesystemAdapter {
    provider: Id,
    root: PathBuf,
}

impl FilesystemAdapter {
    /// Creates an adapter over an existing directory.
    ///
    /// The root is canonicalized once, so later symlink changes cannot widen
    /// the sandbox.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] when the root cannot be canonicalized or is not a
    /// directory.
    pub fn new(provider: Id, root: impl AsRef<Path>) -> Result<Self> {
        let root = fs::canonicalize(root.as_ref()).map_err(|error| Error::Io {
            detail: format!(
                "could not open catalog storage root {}: {error}",
                root.as_ref().display()
            ),
        })?;
        if !root.is_dir() {
            return Err(Error::validation(format!(
                "catalog storage root {} is not a directory",
                root.display()
            )));
        }
        Ok(Self { provider, root })
    }

    /// Canonical root.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn contained(&self, locator: &str) -> Result<PathBuf> {
        let key = Path::new(locator.trim());
        reject_parent(key, "filesystem locator")?;
        let joined = if key.as_os_str().is_empty() {
            self.root.clone()
        } else if key.is_absolute() {
            key.to_path_buf()
        } else {
            self.root.join(key)
        };
        let normalized = lexically_normalize(&joined);
        if !normalized.starts_with(&self.root) {
            return Err(Error::validation(format!(
                "locator {locator:?} escapes storage root {}",
                self.root.display()
            )));
        }
        Ok(normalized)
    }

    fn existing(&self, locator: &str) -> Result<PathBuf> {
        let path = self.contained(locator)?;
        let canonical = fs::canonicalize(&path).map_err(|error| Error::Io {
            detail: format!("could not resolve {}: {error}", path.display()),
        })?;
        if !canonical.starts_with(&self.root) {
            return Err(Error::validation(format!(
                "locator {locator:?} resolves outside storage root {}",
                self.root.display()
            )));
        }
        Ok(canonical)
    }

    fn relative(&self, path: &Path) -> String {
        path.strip_prefix(&self.root).map_or_else(
            |_| path.display().to_string(),
            |value| value.to_string_lossy().replace('\\', "/"),
        )
    }

    fn metadata(&self, path: &Path, kind: ObjectKind) -> Result<ObjectMetadata> {
        let metadata = fs::metadata(path).map_err(|error| Error::Io {
            detail: format!("could not stat {}: {error}", path.display()),
        })?;
        Ok(ObjectMetadata {
            locator: self.relative(path),
            uri: path_uri(path),
            kind,
            size: metadata.is_file().then_some(metadata.len()),
            modified: metadata.modified().ok().map(DateTime::<Utc>::from),
        })
    }
}

impl StorageAdapter for FilesystemAdapter {
    fn provider(&self) -> &Id {
        &self.provider
    }

    fn kind(&self) -> StorageKind {
        StorageKind::Filesystem
    }

    fn describe(&self) -> StorageDescriptor {
        StorageDescriptor {
            provider: self.provider.clone(),
            kind: StorageKind::Filesystem,
            root: self.root.display().to_string(),
            capabilities: StorageCapabilities::default(),
        }
    }

    fn resolve(&self, locator: &str) -> Result<ResolvedLocation> {
        let path = self.contained(locator)?;
        Ok(ResolvedLocation {
            provider: self.provider.clone(),
            kind: StorageKind::Filesystem,
            uri: path_uri(&path),
            bucket: None,
            key: Some(self.relative(&path)),
            scope: if path == self.root || path.is_dir() {
                LocationScope::Root
            } else {
                LocationScope::Object
            },
            reference_only: false,
        })
    }

    fn stat(&self, locator: &str) -> Result<ObjectMetadata> {
        let path = self.existing(locator)?;
        let kind = if path.is_dir() {
            ObjectKind::Directory
        } else {
            ObjectKind::File
        };
        self.metadata(&path, kind)
    }

    fn list(&self, locator: &str, recursive: bool) -> Result<Vec<ObjectMetadata>> {
        let path = self.existing(locator)?;
        if !path.is_dir() {
            return Ok(vec![self.metadata(&path, ObjectKind::File)?]);
        }
        let mut results = Vec::new();
        let mut pending = vec![path];
        while let Some(directory) = pending.pop() {
            let entries = fs::read_dir(&directory).map_err(|error| Error::Io {
                detail: format!("could not list {}: {error}", directory.display()),
            })?;
            for entry in entries {
                let entry = entry.map_err(|error| Error::Io {
                    detail: format!("could not read directory entry: {error}"),
                })?;
                let file_type = entry.file_type().map_err(|error| Error::Io {
                    detail: format!("could not stat {}: {error}", entry.path().display()),
                })?;
                if file_type.is_symlink() {
                    continue;
                }
                let child = entry.path();
                if child.is_dir() {
                    results.push(self.metadata(&child, ObjectKind::Directory)?);
                    if recursive {
                        pending.push(child);
                    }
                } else {
                    results.push(self.metadata(&child, ObjectKind::File)?);
                }
            }
        }
        results.sort_by(|left, right| left.locator.cmp(&right.locator));
        Ok(results)
    }

    fn read(&self, locator: &str) -> Result<Vec<u8>> {
        let path = self.existing(locator)?;
        if !path.is_file() {
            return Err(Error::validation(format!(
                "{} is not a file",
                path.display()
            )));
        }
        fs::read(&path).map_err(|error| Error::Io {
            detail: format!("could not read {}: {error}", path.display()),
        })
    }
}

/// Normalizes `.` components without touching the filesystem.
fn lexically_normalize(path: &Path) -> PathBuf {
    let mut result = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                result.pop();
            }
            other => result.push(other.as_os_str()),
        }
    }
    result
}

/// An S3-style reference adapter.
///
/// This adapter never performs network I/O. It parses and validates bucket,
/// prefix, and object references so the catalog can record them, and reports
/// [`Error::Unsupported`] for anything that would need a client.
pub struct ObjectStoreAdapter {
    provider: Id,
    bucket: String,
    endpoint: Option<String>,
    root_prefix: Option<String>,
}

impl ObjectStoreAdapter {
    /// Creates an adapter for one bucket.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Validation`] for an empty bucket or a root prefix
    /// containing `..`.
    pub fn new(
        provider: Id,
        bucket: impl Into<String>,
        endpoint: Option<String>,
        root_prefix: Option<String>,
    ) -> Result<Self> {
        let bucket = bucket.into();
        if bucket.trim().is_empty() {
            return Err(Error::validation("object storage bucket must not be empty"));
        }
        if bucket.contains('/') {
            return Err(Error::validation(
                "object storage bucket must not contain '/'",
            ));
        }
        let root_prefix = root_prefix.map(|prefix| {
            prefix
                .trim()
                .trim_matches('/')
                .trim_start_matches("./")
                .to_owned()
        });
        if let Some(prefix) = &root_prefix {
            reject_parent(Path::new(prefix), "object storage root prefix")?;
        }
        Ok(Self {
            provider,
            bucket,
            endpoint,
            root_prefix: root_prefix.filter(|prefix| !prefix.is_empty()),
        })
    }

    /// Bucket name.
    #[must_use]
    pub fn bucket(&self) -> &str {
        &self.bucket
    }

    /// Endpoint, when configured.
    #[must_use]
    pub fn endpoint(&self) -> Option<&str> {
        self.endpoint.as_deref()
    }

    /// Root prefix, when configured.
    #[must_use]
    pub fn root_prefix(&self) -> Option<&str> {
        self.root_prefix.as_deref()
    }

    /// Resolves a key under the configured root prefix as a single object.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Validation`] for an invalid key.
    pub fn object_reference(&self, key: &str) -> Result<ResolvedLocation> {
        let key = self.full_key(key)?;
        if key.is_empty() {
            return Err(Error::validation(
                "an object reference requires a non-empty key",
            ));
        }
        Ok(self.location(key, LocationScope::Object))
    }

    /// Resolves the configured root (bucket plus optional prefix).
    ///
    /// # Errors
    ///
    /// Returns [`Error::Validation`] when the prefix is invalid.
    pub fn root_reference(&self) -> Result<ResolvedLocation> {
        let key = self.root_prefix.clone().unwrap_or_default();
        Ok(self.location(key, LocationScope::Root))
    }

    fn full_key(&self, key: &str) -> Result<String> {
        let key = key.trim().trim_matches('/');
        if key.is_empty() {
            return Ok(self.root_prefix.clone().unwrap_or_default());
        }
        reject_parent(Path::new(key), "object key")?;
        if key.contains('\\') {
            return Err(Error::validation(
                "object keys must use '/' as the separator",
            ));
        }
        let combined = match &self.root_prefix {
            Some(prefix) if key != prefix => format!("{prefix}/{key}"),
            _ => key.to_owned(),
        };
        Ok(combined)
    }

    fn location(&self, key: String, scope: LocationScope) -> ResolvedLocation {
        let uri = if key.is_empty() {
            format!("s3://{}", self.bucket)
        } else {
            format!("s3://{}/{}", self.bucket, key)
        };
        ResolvedLocation {
            provider: self.provider.clone(),
            kind: StorageKind::ObjectStorage,
            uri,
            bucket: Some(self.bucket.clone()),
            key: (!key.is_empty()).then_some(key),
            scope,
            reference_only: true,
        }
    }

    fn parse(&self, locator: &str) -> Result<(String, LocationScope)> {
        let locator = locator.trim();
        if !locator.starts_with("s3://") {
            let key = self.full_key(locator)?;
            return Ok((key, LocationScope::Object));
        }
        let remainder = locator.trim_start_matches("s3://");
        let (bucket, key) = remainder.split_once('/').unwrap_or((remainder, ""));
        if bucket != self.bucket {
            return Err(Error::validation(format!(
                "object reference {locator:?} names bucket {bucket:?}, but provider {} is bound to {:?}",
                self.provider, self.bucket
            )));
        }
        if key.contains('?') || key.contains('#') {
            return Err(Error::validation(
                "object references must not contain query strings or fragments",
            ));
        }
        reject_parent(Path::new(key), "object key")?;
        let scope = if key.is_empty() || key.ends_with('/') {
            LocationScope::Root
        } else {
            LocationScope::Object
        };
        let key = key.trim_matches('/').to_owned();
        Ok((key, scope))
    }

    fn unsupported(&self, operation: &str) -> Error {
        Error::Unsupported {
            operation: format!(
                "{operation} on bucket {:?} (object storage adapter is reference-only; \
                 configure a client adapter for data access)",
                self.bucket
            ),
        }
    }
}

impl StorageAdapter for ObjectStoreAdapter {
    fn provider(&self) -> &Id {
        &self.provider
    }

    fn kind(&self) -> StorageKind {
        StorageKind::ObjectStorage
    }

    fn describe(&self) -> StorageDescriptor {
        StorageDescriptor {
            provider: self.provider.clone(),
            kind: StorageKind::ObjectStorage,
            root: format!("s3://{}", self.bucket),
            capabilities: StorageCapabilities {
                reference_only: true,
                ..StorageCapabilities::default()
            },
        }
    }

    fn resolve(&self, locator: &str) -> Result<ResolvedLocation> {
        if locator.trim().is_empty() {
            return self.root_reference();
        }
        let (key, scope) = self.parse(locator)?;
        Ok(self.location(key, scope))
    }

    fn stat(&self, _locator: &str) -> Result<ObjectMetadata> {
        Err(self.unsupported("stat"))
    }

    fn list(&self, _locator: &str, _recursive: bool) -> Result<Vec<ObjectMetadata>> {
        Err(self.unsupported("list"))
    }

    fn read(&self, _locator: &str) -> Result<Vec<u8>> {
        Err(self.unsupported("read"))
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;
    use crate::vocab;

    #[test]
    fn filesystem_rejects_traversal() {
        let directory = tempfile::tempdir().unwrap();
        let adapter =
            FilesystemAdapter::new(vocab::filesystem_provider(), directory.path()).unwrap();
        assert!(adapter.stat("../secret").is_err());
        assert!(adapter.resolve("../../etc/passwd").is_err());
    }

    #[test]
    fn filesystem_lists_and_reads_a_tree() {
        let directory = tempfile::tempdir().unwrap();
        fs::create_dir(directory.path().join("nested")).unwrap();
        fs::File::create(directory.path().join("a.txt"))
            .unwrap()
            .write_all(b"alpha")
            .unwrap();
        fs::File::create(directory.path().join("nested/b.txt"))
            .unwrap()
            .write_all(b"beta")
            .unwrap();
        let adapter =
            FilesystemAdapter::new(vocab::filesystem_provider(), directory.path()).unwrap();

        let listed = adapter.list("", true).unwrap();
        let names: Vec<&str> = listed.iter().map(|entry| entry.locator.as_str()).collect();
        assert!(names.contains(&"a.txt"));
        assert!(names.contains(&"nested/b.txt"));
        assert_eq!(adapter.read("nested/b.txt").unwrap(), b"beta");
    }

    #[test]
    fn object_store_resolves_root_and_full_paths() {
        let provider = vocab::object_storage_provider();
        let adapter =
            ObjectStoreAdapter::new(provider, "acme-data", None, Some("warehouse".to_owned()))
                .unwrap();

        let root = adapter.root_reference().unwrap();
        assert_eq!(root.uri, "s3://acme-data/warehouse");
        assert_eq!(root.scope, LocationScope::Root);

        let object = adapter.resolve("s3://acme-data/warehouse/a.json").unwrap();
        assert_eq!(object.uri, "s3://acme-data/warehouse/a.json");
        assert_eq!(object.scope, LocationScope::Object);
        assert!(object.reference_only);

        let relative = adapter.object_reference("b.json").unwrap();
        assert_eq!(relative.uri, "s3://acme-data/warehouse/b.json");

        assert!(adapter.resolve("s3://other-bucket/a.json").is_err());
        assert!(adapter.resolve("s3://acme-data/warehouse/../x").is_err());
        assert!(matches!(
            adapter.read("a.json"),
            Err(Error::Unsupported { .. })
        ));
    }
}
