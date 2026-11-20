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
    Issue, MAX_IMPORTS, MAX_REVISIONS, Preview, Revision, RevisionSource, check_length, dna, eft,
    eft_cfg, esi_import, model::Imported, xml,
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

type ParsedRevision = Result<(Revision, Vec<Issue>), Issue>;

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
            parsed.push((format, revisions));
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
                    .map(|(input, parsed)| {
                        match parsed.and_then(|(revision, issues)| {
                            workspaces
                                .insert(
                                    workspace.expect("a successful parse has a workspace"),
                                    revision,
                                )
                                .map(|revision| (revision, issues))
                        }) {
                            Ok((revision, issues)) if issues.is_empty() => {
                                Imported::Accepted { input, revision }
                            }
                            Ok((revision, issues)) => Imported::Partial {
                                input,
                                revision,
                                issues,
                            },
                            Err(issue) => Imported::Rejected { input, issue },
                        }
                    })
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
            let parsed = esi_import::import(&self.catalog, &raw, 0);
            if let Err(issue) = &parsed
                && issue.code == "invalid_esi"
            {
                return Err(file_issue(issue.clone(), &field));
            }
            (
                FileFormat::Esi,
                parsed.and_then(|(title, fit, issues)| {
                    new_revision(title, fit, RevisionSource::Esi(raw.clone()), issues)
                }),
            )
        } else if looks_like_dna(first) {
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
            .map(|(revision, issues)| {
                (
                    revision,
                    issues
                        .into_iter()
                        .map(|issue| file_issue(issue, &fitting_field))
                        .collect(),
                )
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
        let hull = filename.split('.').next().unwrap_or_default();
        if eft::port_type_name(hull) != self.catalog.export_name(crate::refine_data::KESTREL) {
            return Ok(vec![Err(Issue::new(
                "unsupported_ship",
                format!("{field}.fittings[0]"),
                format!(
                    "Pyfa uses '{hull}' from the filename as the hull for an EFT Config file. Use a supported Kestrel filename."
                ),
                false,
            ))]);
        }
        Ok(eft_cfg::import_file(&self.catalog, raw, field, remaining)?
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
    Ok((
        Revision::new(None, title.into(), source, Arc::new(fit))?,
        issues,
    ))
}

fn file_issue(mut issue: Issue, field: &str) -> Issue {
    issue.field = match issue.field.strip_prefix("inputs[0]") {
        Some(suffix) => format!("{field}{suffix}"),
        None => field.to_owned(),
    };
    issue
}

pub(super) fn looks_like_dna(line: &str) -> bool {
    standard_dna_suffix(line).is_some()
        || line.match_indices("<url=fitting:").any(|(start, prefix)| {
            standard_dna_suffix(&line[start + prefix.len()..])
                .and_then(|suffix| suffix.strip_prefix('>'))
                .and_then(|suffix| suffix.split_once("</url>"))
                .is_some_and(|(name, _)| !name.is_empty() && !name.contains(['<', '>']))
        })
        || line
            .match_indices("DNA:")
            .any(|(start, prefix)| after_decimal_prefix(&line[start + prefix.len()..]).is_some())
}

fn standard_dna_suffix(line: &str) -> Option<&str> {
    let mut tail = after_decimal_prefix(line)?;
    while let Some(rest) = tail.strip_prefix(':') {
        if let Some(suffix) = rest.strip_prefix(':') {
            return Some(suffix);
        }
        let quantity = after_decimal_prefix(rest)?.strip_prefix(';')?;
        tail = after_decimal_prefix(quantity)?;
    }
    None
}

fn after_decimal_prefix(text: &str) -> Option<&str> {
    let tail = text.trim_start_matches(|c: char| c.is_ascii_digit());
    (tail.len() < text.len()).then_some(tail)
}

fn unrecognized(field: &str) -> Issue {
    Issue::new(
        "unrecognized_fit_file",
        field,
        "No supported EVE XML, EFT Config, ESI JSON or standard Ship DNA signature was found.",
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
    if !local_path(&resolved) || !fs::metadata(&resolved).map_err(io_issue)?.is_file() {
        return Err(Issue::new(
            "invalid_file_path",
            field,
            "Supply a regular fitting file.",
            false,
        ));
    }
    let file = File::open(resolved).map_err(io_issue)?;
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
