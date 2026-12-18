//! Native file selection and Pyfa Port dispatch into immutable workspace revisions.

use std::{
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use super::{
    Issue, MAX_IMPORTS, MAX_REVISIONS, ParsedImport, Preview, Revision, RevisionSource,
    check_length, dna, eft, eft_cfg, esi_import, model::Imported, xml,
};

pub(super) const MAX_FILE_BYTES: usize = 64 * 1024;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImportFitFiles {
    pub workspace: Option<u64>,
    /// Absolute local paths in selection order.
    pub paths: Vec<PathBuf>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct FitFilesImport {
    /// Omitted when no workspace was supplied and no fitting was imported.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace: Option<u64>,
    pub files: Vec<FitFileImport>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct FitFileImport {
    /// Zero-based index into the request's paths.
    pub input: usize,
    pub format: FileFormat,
    /// In source order. The outcome input index is relative to this file.
    pub fittings: Vec<Imported>,
}

#[derive(Clone, Copy, Debug, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FileFormat {
    Empty,
    Xml,
    EftCfg,
    Esi,
    Dna,
}

type ParsedRevision = Result<ParsedImport, Issue>;

impl Preview {
    pub async fn import_fit_files<F>(
        self: &Arc<Self>,
        request: ImportFitFiles,
        cancellation: &CancellationToken,
        mut progress: impl FnMut(usize, usize) -> F,
    ) -> Result<FitFilesImport, Issue>
    where
        F: Future<Output = ()>,
    {
        let count = request.paths.len();
        check_length("paths", count, MAX_IMPORTS)?;
        let mut remaining = MAX_REVISIONS;
        let mut parsed = Vec::with_capacity(count);
        for (index, path) in request.paths.into_iter().enumerate() {
            check_cancelled(cancellation)?;
            let preview = self.clone();
            let (format, revisions) =
                tokio::task::spawn_blocking(move || preview.parse_file(&path, index, remaining))
                    .await
                    .map_err(|_| {
                        Issue::new(
                            "file_import_failed",
                            "paths",
                            "The file worker stopped. No revisions were added.",
                            true,
                        )
                    })??;
            if revisions.len() > remaining {
                return Err(too_many_fittings(&format!("paths[{index}]")));
            }
            remaining -= revisions.len();
            let mut completed = Vec::with_capacity(revisions.len());
            for (fitting, candidate) in revisions.into_iter().enumerate() {
                check_cancelled(cancellation)?;
                let field = format!("paths[{index}].fittings[{fitting}]");
                completed.push(self.complete_import(candidate, &field, cancellation).await);
            }
            parsed.push((format, completed));
            progress(index + 1, count).await;
        }

        let accepted = parsed
            .iter()
            .flat_map(|(_, revisions)| revisions)
            .filter(|result| result.is_ok())
            .count();
        let mut workspaces = self.lock()?;
        check_cancelled(cancellation)?;
        if let Some(workspace) = request.workspace
            && workspaces.get(workspace)?.len() + accepted > MAX_REVISIONS
        {
            return Err(Issue::new(
                "resource_limit",
                "workspace",
                "Choose a workspace with room for the batch. No revisions were added.",
                true,
            ));
        }
        let workspace = if accepted > 0 {
            Some(workspaces.select(request.workspace)?)
        } else {
            request.workspace
        };
        let files = parsed
            .into_iter()
            .enumerate()
            .map(|(input, (format, revisions))| {
                let fittings = revisions
                    .into_iter()
                    .enumerate()
                    .map(|(input, parsed)| workspaces.publish_import(workspace, input, parsed))
                    .collect();
                FitFileImport {
                    input,
                    format,
                    fittings,
                }
            })
            .collect();
        Ok(FitFilesImport { workspace, files })
    }

    fn parse_file(
        &self,
        path: &Path,
        index: usize,
        remaining: usize,
    ) -> Result<(FileFormat, Vec<ParsedRevision>), Issue> {
        let field = format!("paths[{index}]");
        let raw: Arc<str> = read_fit_file(path, &field)?.into();
        let Some(first) = eft::first_content_line(&raw) else {
            if raw.is_empty() {
                return Ok((FileFormat::Empty, Vec::new()));
            }
            return Err(unrecognized(&field));
        };
        if eft_cfg::has_xml_declaration(first) {
            let fittings =
                xml::import_file(&self.catalog, &self.browse_index, &raw, &field, remaining)?;
            let revisions = fittings
                .into_iter()
                .map(|fit| {
                    let fit = fit?;
                    let source = RevisionSource::XmlFile {
                        raw: raw.clone(),
                        notes: fit.notes.into(),
                    };
                    new_revision(fit.title, fit.fit, source, fit.issues)
                })
                .collect();
            return Ok((FileFormat::Xml, revisions));
        }
        if first.starts_with('[') && first.contains(']') {
            return Ok((
                FileFormat::EftCfg,
                self.parse_config_file(path, &raw, &field, remaining)?,
            ));
        }
        let fitting_field = format!("{field}.fittings[0]");
        let (format, result) = if first.starts_with('{') {
            let parsed = esi_import::import(&self.catalog, raw, 0);
            if let Err(issue) = &parsed
                && issue.code == "invalid_esi"
            {
                return Err(file_issue(issue.clone(), &field));
            }
            (FileFormat::Esi, parsed)
        } else if dna::signature(first).is_some() {
            (
                FileFormat::Dna,
                dna::import(&raw).and_then(|(title, fit)| {
                    new_revision(title, fit, RevisionSource::Dna(raw.clone()), Vec::new())
                }),
            )
        } else {
            return Err(unrecognized(&field));
        };
        let result = result
            .map_err(|issue| file_issue(issue, &fitting_field))
            .map(|mut parsed| {
                for issue in parsed.issues.iter_mut().chain(&mut parsed.warnings) {
                    locate_file_issue(issue, &fitting_field);
                }
                parsed
            });
        Ok((format, vec![result]))
    }

    fn parse_config_file(
        &self,
        path: &Path,
        raw: &Arc<str>,
        field: &str,
        remaining: usize,
    ) -> Result<Vec<ParsedRevision>, Issue> {
        let filename = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        // Pyfa uses everything before the first dot, independently of the extension.
        let hull_name = filename.split('.').next().unwrap_or_default();
        let hull = self
            .catalog
            .type_id(eft::port_type_name(hull_name))
            .filter(|&hull| eft_cfg::supports_hull(hull));
        let Some(hull) = hull else {
            return Ok(vec![Err(Issue::new(
                "unsupported_ship",
                format!("{field}.fittings[0]"),
                format!(
                    "Pyfa uses '{hull_name}' from the filename as the hull. Use a Kestrel or Helios filename."
                ),
                false,
            ))]);
        };
        Ok(eft_cfg::import_file(
            &self.catalog,
            &self.browse_index,
            raw,
            field,
            remaining,
            hull,
        )?
        .into_iter()
        .map(|parsed| {
            let parsed = parsed?;
            let source = RevisionSource::EftCfgFile {
                raw: raw.clone(),
                notes: parsed.notes.map(Arc::from),
            };
            new_revision(parsed.title, parsed.fit, source, parsed.issues)
        })
        .collect())
    }
}

fn new_revision(
    title: impl Into<Arc<str>>,
    fit: crate::Fit,
    source: RevisionSource,
    issues: Vec<Issue>,
) -> ParsedRevision {
    Ok(ParsedImport::new(
        Revision::new(None, title.into(), source, Arc::new(fit))?,
        issues,
    ))
}

fn file_issue(mut issue: Issue, field: &str) -> Issue {
    locate_file_issue(&mut issue, field);
    issue
}

fn locate_file_issue(issue: &mut Issue, field: &str) {
    issue.field = match issue.field.strip_prefix("inputs[0]") {
        Some(suffix) => format!("{field}{suffix}"),
        None => field.to_owned(),
    };
}

fn unrecognized(field: &str) -> Issue {
    Issue::new(
        "unrecognized_fit_file",
        field,
        "No supported EVE XML, EFT Config, ESI JSON or Ship DNA signature was found.",
        false,
    )
}

fn too_many_fittings(field: &str) -> Issue {
    Issue::new(
        "resource_limit",
        field,
        format!("Use at most {MAX_REVISIONS} fittings across the batch. No revisions were added."),
        false,
    )
}

fn check_cancelled(cancellation: &CancellationToken) -> Result<(), Issue> {
    if cancellation.is_cancelled() {
        return Err(Issue::new(
            "cancelled",
            "paths",
            "File import was cancelled before adding revisions.",
            true,
        ));
    }
    Ok(())
}

fn read_fit_file(path: &Path, field: &str) -> Result<String, Issue> {
    if !path.is_absolute() || !local_path(path) {
        return Err(Issue::new(
            "invalid_file_path",
            field,
            "Supply an absolute local fitting-file path.",
            false,
        ));
    }
    let io_issue = |error: std::io::Error| {
        Issue::new(
            "fit_file_unavailable",
            field,
            format!("Cannot read the fitting file. {error}"),
            false,
        )
    };
    let resolved = path.canonicalize().map_err(io_issue)?;
    let metadata = fs::metadata(&resolved).map_err(io_issue)?;
    if !local_path(&resolved) || !metadata.is_file() {
        return Err(Issue::new(
            "invalid_file_path",
            field,
            "Supply a regular fitting file.",
            false,
        ));
    }
    #[cfg(windows)]
    let file = File::open(&resolved).map_err(io_issue)?;
    #[cfg(unix)]
    let file = {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        // A failed parse still closes its descriptor. Closing even an alias
        // of the profile database or WAL index drops the process's SQLite
        // locks. Reject reserved leaves and hard links *before* opening.
        let leaf = resolved.file_name().unwrap_or_default();
        if metadata.nlink() != 1
            || [
                "saveddata.db",
                "saveddata.db-journal",
                "saveddata.db-wal",
                "saveddata.db-shm",
            ]
            .iter()
            .any(|name| {
                leaf.as_encoded_bytes()
                    .eq_ignore_ascii_case(name.as_bytes())
            })
        {
            return Err(Issue::new(
                "invalid_file_path",
                field,
                "Use a single-link fitting file outside Pyfa's database and journals.",
                false,
            ));
        }
        let parent = File::options()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(resolved.parent().expect("an absolute file has a parent"))
            .map_err(io_issue)?;
        let file = crate::unix_files::child(&parent, leaf, libc::O_RDONLY).map_err(io_issue)?;
        let held = file.metadata().map_err(io_issue)?;
        if held.nlink() != 1 || (held.dev(), held.ino()) != (metadata.dev(), metadata.ino()) {
            return Err(Issue::new(
                "invalid_file_path",
                field,
                "The fitting file changed while opening it.",
                false,
            ));
        }
        file
    };
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(io_issue)?;
    if bytes.len() > MAX_FILE_BYTES {
        return Err(Issue::new(
            "resource_limit",
            field,
            format!("A fitting file can have at most {MAX_FILE_BYTES} bytes."),
            false,
        ));
    }
    let encoding_error = || {
        Issue::new(
            "unsupported_file_encoding",
            field,
            "Use valid UTF-8 or UTF-16 with a byte-order mark.",
            false,
        )
    };
    if bytes.starts_with(&[0xff, 0xfe, 0, 0]) || bytes.starts_with(&[0, 0, 0xfe, 0xff]) {
        return Err(encoding_error());
    }
    if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
        let (pairs, remainder) = bytes[2..].as_chunks::<2>();
        if !remainder.is_empty() {
            return Err(encoding_error());
        }
        let little_endian = bytes[0] == 0xff;
        let units: Vec<_> = pairs
            .iter()
            .map(|&pair| {
                if little_endian {
                    u16::from_le_bytes(pair)
                } else {
                    u16::from_be_bytes(pair)
                }
            })
            .collect();
        return String::from_utf16(&units).map_err(|_| encoding_error());
    }
    let text = String::from_utf8(bytes).map_err(|_| encoding_error())?;
    Ok(match text.strip_prefix('\u{feff}') {
        Some(raw) => raw.to_owned(),
        None => text,
    })
}

#[cfg(windows)]
pub(super) fn local_path(path: &Path) -> bool {
    use std::{
        os::windows::ffi::OsStrExt,
        path::{Component, Prefix},
    };
    let mut components = path.components();
    matches!(components.next(), Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        && components.all(|component| {
            !component
                .as_os_str()
                .encode_wide()
                .any(|unit| unit == u16::from(b':'))
        })
}

#[cfg(not(windows))]
pub(super) fn local_path(_: &Path) -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn file_import_cannot_unlock_a_profile_or_its_wal_index() {
        use crate::preview::profiles::writer_probe;
        use rusqlite::Connection;
        use std::os::unix::fs::symlink;
        for mode in ["delete", "wal"] {
            let root =
                std::env::temp_dir().join(format!("rufa-file-import-{}", uuid::Uuid::new_v4()));
            fs::create_dir(&root).unwrap();
            let path = root.join("saveddata.db");
            let db = Connection::open(&path).unwrap();
            db.pragma_update(None, "journal_mode", mode).unwrap();
            db.execute_batch("CREATE TABLE example(id); BEGIN IMMEDIATE")
                .unwrap();
            let target = if mode == "wal" {
                root.join("saveddata.db-shm")
            } else {
                path.clone()
            };
            let alias = root.join("ship.cfg");
            symlink(&target, &alias).unwrap();
            let issue = read_fit_file(&alias, "paths[0]");
            writer_probe::assert_locked(&root);
            assert_eq!(issue.unwrap_err().code, "invalid_file_path");
            fs::remove_file(&alias).unwrap();
            fs::hard_link(&target, &alias).unwrap();
            assert_eq!(
                read_fit_file(&alias, "paths[0]").unwrap_err().code,
                "invalid_file_path"
            );
            writer_probe::assert_locked(&root);
            drop(db);
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    #[ignore = "requires the pinned Pyfa eve.db via RUFA_EVE_DB"]
    fn cancellation_after_parse_leaves_existing_workspace_intact() {
        let database = std::env::var_os("RUFA_EVE_DB").expect("set RUFA_EVE_DB");
        let preview = Arc::new(Preview::open(Path::new(&database)).unwrap());
        let work = std::env::temp_dir().join(format!("rufa-fit-files-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&work).unwrap();
        let path = work.join("Kestrel.cfg");
        fs::write(&path, "[Import cancellation]\nLight Missile Launcher I\n").unwrap();
        let workspace = preview.lock().unwrap().select(None).unwrap();
        let cancellation = CancellationToken::new();
        let result = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(preview.import_fit_files(
                ImportFitFiles {
                    workspace: Some(workspace),
                    paths: vec![path.clone()],
                },
                &cancellation,
                |done, total| {
                    assert_eq!((done, total), (1, 1));
                    cancellation.cancel();
                    async {}
                },
            ));
        fs::remove_file(path).unwrap();
        fs::remove_dir(work).unwrap();
        assert_eq!(result.unwrap_err().code, "cancelled");
        assert!(preview.lock().unwrap().get(workspace).unwrap().is_empty());
    }
}
