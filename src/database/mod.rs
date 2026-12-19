use std::fs;
use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension};

use crate::package::PackageFormat;
use crate::utils::Result;

/// Record of an installed package stored in the local SQLite database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledPackage {
    pub name: String,
    pub version: String,
    pub installed_at: String,
    pub source_repo: String,
    pub downloaded_file: String,
    pub sha256: String,
    pub format: PackageFormat,
}

/// SQLite-backed local package database.
pub struct Database {
    conn: Connection,
}

impl Database {
    /// Opens (or creates) the SQLite database at `path` and ensures the schema is initialized.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let conn = Connection::open(path)?;
        let db = Self { conn };
        db.init_schema()?;
        Ok(db)
    }

    /// Opens an in-memory SQLite database (primarily for testing).
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        let db = Self { conn };
        db.init_schema()?;
        Ok(db)
    }

    fn init_schema(&self) -> Result<()> {
        self.conn.execute_batch(
            "
            PRAGMA foreign_keys = ON;

            CREATE TABLE IF NOT EXISTS packages (
                name            TEXT PRIMARY KEY,
                version         TEXT NOT NULL,
                installed_at    TEXT NOT NULL,
                source_repo     TEXT NOT NULL,
                downloaded_file TEXT NOT NULL,
                sha256          TEXT NOT NULL,
                format          TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS installed_files (
                id           INTEGER PRIMARY KEY AUTOINCREMENT,
                package_name TEXT NOT NULL,
                file_path    TEXT NOT NULL UNIQUE,
                FOREIGN KEY (package_name) REFERENCES packages(name) ON DELETE CASCADE
            );

            CREATE TABLE IF NOT EXISTS dependencies (
                id           INTEGER PRIMARY KEY AUTOINCREMENT,
                package_name TEXT NOT NULL,
                dependency   TEXT NOT NULL,
                FOREIGN KEY (package_name) REFERENCES packages(name) ON DELETE CASCADE
            );
            ",
        )?;
        Ok(())
    }

    /// Records or updates an installed package along with its owned files and dependencies.
    pub fn record_install(
        &mut self,
        pkg: &InstalledPackage,
        files: &[String],
        deps: &[String],
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM packages WHERE name = ?1", params![pkg.name])?;
        tx.execute(
            "INSERT INTO packages (name, version, installed_at, source_repo, downloaded_file, sha256, format)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                pkg.name,
                pkg.version,
                pkg.installed_at,
                pkg.source_repo,
                pkg.downloaded_file,
                pkg.sha256,
                pkg.format.to_string(),
            ],
        )?;

        for file_path in files {
            tx.execute(
                "INSERT INTO installed_files (package_name, file_path) VALUES (?1, ?2)",
                params![pkg.name, file_path],
            )?;
        }

        for dep in deps {
            tx.execute(
                "INSERT INTO dependencies (package_name, dependency) VALUES (?1, ?2)",
                params![pkg.name, dep],
            )?;
        }

        tx.commit()?;
        Ok(())
    }

    /// Fetches metadata for a single installed package by name.
    pub fn get_package(&self, name: &str) -> Result<Option<InstalledPackage>> {
        let mut stmt = self.conn.prepare(
            "SELECT name, version, installed_at, source_repo, downloaded_file, sha256, format
             FROM packages WHERE name = ?1",
        )?;
        let row = stmt
            .query_row(params![name], |r| {
                let format_str: String = r.get(6)?;
                let format = format_str.parse::<PackageFormat>().map_err(|e| {
                    rusqlite::Error::FromSqlConversionFailure(
                        6,
                        rusqlite::types::Type::Text,
                        Box::new(e),
                    )
                })?;
                Ok(InstalledPackage {
                    name: r.get(0)?,
                    version: r.get(1)?,
                    installed_at: r.get(2)?,
                    source_repo: r.get(3)?,
                    downloaded_file: r.get(4)?,
                    sha256: r.get(5)?,
                    format,
                })
            })
            .optional()?;
        Ok(row)
    }

    /// Lists all installed packages ordered by name.
    pub fn list_packages(&self) -> Result<Vec<InstalledPackage>> {
        let mut stmt = self.conn.prepare(
            "SELECT name, version, installed_at, source_repo, downloaded_file, sha256, format
             FROM packages ORDER BY name ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            let format_str: String = r.get(6)?;
            let format = format_str.parse::<PackageFormat>().map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(
                    6,
                    rusqlite::types::Type::Text,
                    Box::new(e),
                )
            })?;
            Ok(InstalledPackage {
                name: r.get(0)?,
                version: r.get(1)?,
                installed_at: r.get(2)?,
                source_repo: r.get(3)?,
                downloaded_file: r.get(4)?,
                sha256: r.get(5)?,
                format,
            })
        })?;

        let mut result = Vec::new();
        for item in rows {
            result.push(item?);
        }
        Ok(result)
    }

    /// Returns all file paths owned by `package_name`.
    pub fn get_package_files(&self, package_name: &str) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT file_path FROM installed_files WHERE package_name = ?1 ORDER BY file_path ASC",
        )?;
        let rows = stmt.query_map(params![package_name], |r| r.get(0))?;
        let mut files = Vec::new();
        for row in rows {
            files.push(row?);
        }
        Ok(files)
    }

    /// Returns the package name that owns `file_path`, if any.
    pub fn find_file_owner(&self, file_path: &str) -> Result<Option<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT package_name FROM installed_files WHERE file_path = ?1")?;
        let owner = stmt
            .query_row(params![file_path], |r| r.get(0))
            .optional()?;
        Ok(owner)
    }

    /// Returns all recorded dependencies for `package_name`.
    pub fn get_package_dependencies(&self, package_name: &str) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT dependency FROM dependencies WHERE package_name = ?1 ORDER BY id ASC",
        )?;
        let rows = stmt.query_map(params![package_name], |r| r.get(0))?;
        let mut deps = Vec::new();
        for row in rows {
            deps.push(row?);
        }
        Ok(deps)
    }

    /// Deletes a package record (and cascading file/dependency rows) from the database.
    pub fn remove_package(&mut self, name: &str) -> Result<bool> {
        let affected = self
            .conn
            .execute("DELETE FROM packages WHERE name = ?1", params![name])?;
        Ok(affected > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crud_installed_package() {
        let mut db = Database::open_in_memory().unwrap();
        let pkg = InstalledPackage {
            name: "stacher".into(),
            version: "7.0.14".into(),
            installed_at: "2026-12-19T18:00:00Z".into(),
            source_repo: "unirepo-official".into(),
            downloaded_file: "/home/user/.cache/unirepo/Stacher-7.0.14.AppImage".into(),
            sha256: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855".into(),
            format: PackageFormat::AppImage,
        };
        let files = vec![
            "/opt/unirepo/apps/stacher/Stacher-7.0.14.AppImage".into(),
            "/usr/share/applications/unirepo-stacher.desktop".into(),
        ];
        let deps = vec!["fuse3".into()];

        db.record_install(&pkg, &files, &deps).unwrap();

        let fetched = db.get_package("stacher").unwrap().unwrap();
        assert_eq!(fetched, pkg);
        assert_eq!(db.list_packages().unwrap().len(), 1);
        assert_eq!(db.get_package_files("stacher").unwrap(), files);
        assert_eq!(db.get_package_dependencies("stacher").unwrap(), deps);

        assert!(db.remove_package("stacher").unwrap());
        assert!(db.get_package("stacher").unwrap().is_none());
        assert!(db.get_package_files("stacher").unwrap().is_empty());
    }
}
