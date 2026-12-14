//! Package registries (docs/REGISTRY.md §2): npm, cargo (sparse index) and generic
//! packages. Like the rest of this crate it is free of HTTP and database code:
//!
//! * [`names`]: package names, versions, file names and path segment decoding.
//! * [`npm`]: the streaming `npm publish` body splitter, publish validation, packuments.
//! * [`cargo`]: publish metadata, index lines, `config.json`, crate manifests.
//! * [`archive`]: capped, header-only inspection of `.tgz` archives.
//! * [`policy`]: who may read, publish and delete.

pub mod archive;
pub mod cargo;
pub mod names;
pub mod npm;
pub mod policy;

/// The package formats BiGit hosts (the `package_type` column).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PackageType {
    Npm,
    Cargo,
    Generic,
}

impl PackageType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Npm => "npm",
            Self::Cargo => "cargo",
            Self::Generic => "generic",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "npm" => Some(Self::Npm),
            "cargo" => Some(Self::Cargo),
            "generic" => Some(Self::Generic),
            _ => None,
        }
    }
}
