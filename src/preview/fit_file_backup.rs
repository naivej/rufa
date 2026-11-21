//! Export the supported committed fit collection as Pyfa's EVE XML backup.

use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
};

use rusqlite::Connection;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

use super::{
    Issue, MAX_REVISIONS, Preview,
    fit_files::local_path,
    model::ExportedFitFile,
    profile_storage::{check_schema, connect, db_error, read_module_rows},
    xml,
};
use crate::{
    CargoStack, DroneStack, Fit, TypeId,
    refine_cargo::MAX_CARGO_STACKS,
    refine_data::{KESTREL, RIFTER},
};

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BackupSavedFits {
    /// Attached Pyfa profile handle.
    pub profile: u64,
    /// Absolute path for a new file. If the filename has no dot, append .xml.
    pub path: PathBuf,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct SavedFitsBackup {
    pub profile: u64,
    pub path: PathBuf,
    pub fit_ids: Vec<i64>,
    pub bytes: usize,
    pub sha256: String,
}

pub(super) struct SavedCollectionFit {
    pub id: i64,
    pub title: String,
    pub notes: String,
    pub fit: Fit,
    pub rack_rows: [usize; 4],
}

#[derive(Clone, Copy)]
pub(super) enum CollectionOutput {
    Backup,
    Html,
    FitXml,
}

impl CollectionOutput {
    fn name(self) -> &'static str {
        match self {
            Self::Backup => "backup",
            Self::Html => "HTML report",
            Self::FitXml => "fit XML export",
        }
    }

    fn extension(self) -> &'static str {
        match self {
            Self::Backup | Self::FitXml => "xml",
            Self::Html => "html",
        }
    }

    fn failed(self) -> &'static str {
        match self {
            Self::Backup => "fit_backup_failed",
            Self::Html => "html_report_failed",
            Self::FitXml => "fit_xml_export_failed",
        }
    }

    fn exists(self) -> &'static str {
        match self {
            Self::Backup => "fit_backup_exists",
            Self::Html => "html_report_exists",
            Self::FitXml => "fit_xml_export_exists",
        }
    }

    fn unsupported(self) -> &'static str {
        match self {
            Self::Backup => "unsupported_backup_fit",
            Self::Html => "unsupported_html_report_fit",
            Self::FitXml => "unsupported_export_fit",
        }
    }
}

impl Preview {
    pub async fn backup_saved_fits(
        self: &Arc<Self>,
        request: BackupSavedFits,
        cancellation: &CancellationToken,
    ) -> Result<SavedFitsBackup, Issue> {
        let preview = self.clone();
        let cancellation = cancellation.clone();
        tokio::task::spawn_blocking(move || preview.write_fit_backup(request, &cancellation))
            .await
            .map_err(|_| {
                Issue::new(
                    "fit_backup_failed",
                    "path",
                    "The backup worker stopped. Check the destination before retrying.",
                    true,
                )
            })?
    }

    fn write_fit_backup(
        &self,
        request: BackupSavedFits,
        cancellation: &CancellationToken,
    ) -> Result<SavedFitsBackup, Issue> {
        let output = CollectionOutput::Backup;
        let path = collection_path(request.path, output)?;
        let fits = self.read_saved_collection(request.profile, output, cancellation)?;

        let mut text = xml::start_collection(fits.len());
        let quantities = self.engine.dna_charges();
        for SavedCollectionFit {
            id,
            title,
            notes,
            fit,
            ..
        } in &fits
        {
            check_cancelled(cancellation, output)?;
            let annotate = |mut issue: Issue| {
                issue.detail = format!("Saved fit {id}: {} No backup was created.", issue.detail);
                issue
            };
            let admitted: Vec<_> = fit
                .modules
                .iter()
                .map(|module| (super::supported_module(module).slot(), module))
                .collect();
            xml::append_collection_fit(
                &mut text,
                &self.catalog,
                &admitted,
                quantities,
                xml::ExportFitting {
                    title,
                    notes,
                    hull: fit.ship_type_id,
                    cargo: &fit.cargo,
                    drones: &fit.drones,
                    cargo_names: xml::CargoNames::RestoreChecked(&self.browse_index),
                },
            )
            .map_err(annotate)?;
        }
        xml::finish_collection(&mut text, fits.len());
        if text.len() > super::fit_files::MAX_FILE_BYTES {
            return Err(Issue::new(
                "resource_limit",
                "profile",
                "The XML collection exceeds 64 KiB. No backup was created.",
                false,
            ));
        }
        write_new_collection_file(&path, text.as_bytes(), output, cancellation)?;
        Ok(SavedFitsBackup {
            profile: request.profile,
            path,
            fit_ids: fits.into_iter().map(|entry| entry.id).collect(),
            bytes: text.len(),
            sha256: format!("{:x}", Sha256::digest(text.as_bytes())),
        })
    }

    pub(super) fn read_saved_collection(
        &self,
        profile: u64,
        output: CollectionOutput,
        cancellation: &CancellationToken,
    ) -> Result<Vec<SavedCollectionFit>, Issue> {
        check_cancelled(cancellation, output)?;
        let attachment = self.profiles()?.get(profile)?;
        let mut db = connect(attachment.directory_checked()?)?;
        let snapshot = db.transaction().map_err(db_error)?;
        check_schema(&snapshot)?;
        let fits = snapshot_fits(&snapshot, &self.catalog.xml_files, output, cancellation)?;
        snapshot.commit().map_err(db_error)?;
        attachment.directory_checked()?;
        Ok(fits)
    }
}

fn snapshot_fits(
    db: &Connection,
    file_rules: &xml::FileRules,
    output: CollectionOutput,
    cancellation: &CancellationToken,
) -> Result<Vec<SavedCollectionFit>, Issue> {
    let mut query = db
        .prepare(
            "SELECT ID, shipID,
        CASE WHEN length(CAST(name AS BLOB)) <= 4096 THEN name END,
        CASE WHEN instr(notes, char(0)) > 0 THEN NULL ELSE substr(coalesce(notes, ''), 1, 401) END,
        EXISTS(SELECT 1 FROM fighters WHERE fitID = fits.ID AND coalesce(projected, 0) = 0)
        FROM fits ORDER BY ID LIMIT ?1",
        )
        .map_err(db_error)?;
    let mut rows = query.query([MAX_REVISIONS as i64 + 1]).map_err(db_error)?;
    let mut fits = Vec::new();
    while let Some(row) = rows.next().map_err(db_error)? {
        check_cancelled(cancellation, output)?;
        if fits.len() == MAX_REVISIONS {
            return Err(Issue::new(
                "resource_limit",
                "profile",
                format!(
                    "A collection can contain up to {MAX_REVISIONS} saved fits. No {} was created.",
                    output.name()
                ),
                false,
            ));
        }
        let id = row.get(0).map_err(db_error)?;
        let annotate = |detail| {
            Issue::new(
                output.unsupported(),
                "profile",
                format!("Saved fit {id}: {detail} No {} was created.", output.name()),
                false,
            )
        };
        let hull: TypeId = row.get(1).map_err(db_error)?;
        let title: Option<String> = row.get(2).map_err(db_error)?;
        let title = title
            .ok_or_else(|| annotate("The fit title is missing or exceeds 4096 UTF-8 bytes."))?;
        let notes: Option<String> = row.get(3).map_err(db_error)?;
        let notes = match output {
            CollectionOutput::Backup => {
                notes.ok_or_else(|| annotate("The fit notes contain a NUL character."))?
            }
            CollectionOutput::Html | CollectionOutput::FitXml => String::new(),
        };
        let has_fighters: bool = row.get(4).map_err(db_error)?;
        let is_backup = matches!(output, CollectionOutput::Backup);
        let Some(shape) = file_rules
            .hulls
            .get(&hull)
            .filter(|_| is_backup || matches!(hull, KESTREL | RIFTER))
        else {
            return Err(annotate("The hull is outside the collection scope."));
        };
        if has_fighters {
            return Err(annotate(
                "Fighter equipment is outside the collection scope.",
            ));
        }
        if matches!(output, CollectionOutput::Html)
            && db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM boosters WHERE fitID=?1) OR
                        EXISTS(SELECT 1 FROM fitImplants WHERE fitID=?1)",
                    [id],
                    |row| row.get::<_, bool>(0),
                )
                .map_err(db_error)?
        {
            return Err(annotate(
                "Fitted implants and boosters are outside the HTML report scope.",
            ));
        }
        let mut fit = Fit::from_modules(hull, Vec::new());
        let annotate_issue = |mut issue: Issue| {
            issue.detail = format!(
                "Saved fit {id}: {} No {} was created.",
                issue.detail,
                output.name()
            );
            issue
        };
        let saved = read_module_rows(
            db,
            id,
            shape.racks,
            is_backup || hull == KESTREL,
            is_backup,
            |module, charge| {
                if is_backup {
                    xml::supports_charge(hull, module, charge)
                } else {
                    module.charges.contains(&charge)
                }
            },
        )
        .map_err(annotate_issue)?;
        fit.modules = saved.modules;
        let rack_rows = saved.rack_rows;
        let cargo: Vec<_> = db
            .prepare("SELECT itemID, amount FROM cargo WHERE fitID = ?1 ORDER BY ID LIMIT ?2")
            .map_err(db_error)?
            .query_map([id, MAX_CARGO_STACKS as i64 + 1], |row| {
                Ok(CargoStack {
                    type_id: row.get(0)?,
                    quantity: row.get(1)?,
                })
            })
            .map_err(db_error)?
            .collect::<Result<_, _>>()
            .map_err(db_error)?;
        if cargo.len() > MAX_CARGO_STACKS || (!is_backup && !cargo.is_empty() && hull != KESTREL) {
            return Err(annotate(
                "The cargo exceeds the supported collection scope.",
            ));
        }
        if !is_backup
            && let Some(stack) = cargo
                .iter()
                .find(|stack| !xml::supports_ammunition(hull, stack.type_id))
        {
            return Err(Issue::new(
                output.unsupported(),
                "profile",
                format!(
                    "Saved fit {id}: cargo type {} is outside the supported ammunition. No {} was created.",
                    stack.type_id,
                    output.name()
                ),
                false,
            ));
        }
        fit.cargo = cargo;
        let drones: Vec<_> = db
            .prepare(
                "SELECT itemID, amount, baseItemID IS NOT NULL OR mutaplasmidID IS NOT NULL
            FROM drones WHERE fitID = ?1 AND coalesce(projected, 0) = 0 ORDER BY groupID LIMIT ?2",
            )
            .map_err(db_error)?
            .query_map([id, xml::MAX_DRONE_STACKS as i64 + 1], |row| {
                Ok((
                    DroneStack {
                        type_id: row.get(0)?,
                        quantity: row.get(1)?,
                        active_quantity: 0,
                    },
                    row.get::<_, bool>(2)?,
                ))
            })
            .map_err(db_error)?
            .collect::<Result<_, _>>()
            .map_err(db_error)?;
        if drones.len() > xml::MAX_DRONE_STACKS
            || drones
                .iter()
                .any(|(stack, mutated)| !xml::supports_drone(hull, stack.type_id) || *mutated)
        {
            return Err(annotate(
                "The local drone equipment exceeds the supported collection scope.",
            ));
        }
        fit.drones = drones.into_iter().map(|(stack, _)| stack).collect();
        fits.push(SavedCollectionFit {
            id,
            title,
            notes,
            fit,
            rack_rows,
        });
    }
    Ok(fits)
}

pub(super) async fn export_fit_xml_file(
    path: PathBuf,
    text: String,
    cancellation: &CancellationToken,
) -> Result<ExportedFitFile, Issue> {
    let output = CollectionOutput::FitXml;
    check_cancelled(cancellation, output)?;
    let path = collection_path(path, output)?;
    let cancellation = cancellation.clone();
    tokio::task::spawn_blocking(move || {
        let bytes = text.as_bytes();
        write_new_collection_file(&path, bytes, output, &cancellation)?;
        Ok(ExportedFitFile {
            path,
            bytes: bytes.len(),
            sha256: format!("{:x}", Sha256::digest(bytes)),
        })
    })
    .await
    .map_err(|_| {
        Issue::new(
            output.failed(),
            "path",
            "The export worker stopped. Check the destination before retrying.",
            true,
        )
    })?
}

pub(super) fn collection_path(
    mut path: PathBuf,
    output: CollectionOutput,
) -> Result<PathBuf, Issue> {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return Err(invalid_path(output));
    };
    if !path.is_absolute() || !local_path(&path) {
        return Err(invalid_path(output));
    }
    if !name.contains('.') {
        path.set_file_name(format!("{name}.{}", output.extension()));
    }
    Ok(path)
}

fn invalid_path(output: CollectionOutput) -> Issue {
    Issue::new(
        "invalid_file_path",
        "path",
        format!(
            "Supply an absolute local path for a new {} file.",
            output.name()
        ),
        false,
    )
}

pub(super) fn check_cancelled(
    cancellation: &CancellationToken,
    output: CollectionOutput,
) -> Result<(), Issue> {
    if cancellation.is_cancelled() {
        return Err(Issue::new(
            "cancelled",
            "path",
            format!("The {} was cancelled before publication.", output.name()),
            true,
        ));
    }
    Ok(())
}

pub(super) fn write_new_collection_file(
    path: &Path,
    bytes: &[u8],
    output: CollectionOutput,
    cancellation: &CancellationToken,
) -> Result<(), Issue> {
    let io_issue = |error: std::io::Error| {
        Issue::new(
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                output.exists()
            } else {
                output.failed()
            },
            "path",
            format!("The {} file could not be created. {error}", output.name()),
            false,
        )
    };
    let directory = path
        .parent()
        .ok_or_else(|| invalid_path(output))?
        .canonicalize()
        .map_err(io_issue)?;
    if !local_path(&directory) {
        return Err(invalid_path(output));
    }
    let path = directory.join(path.file_name().ok_or_else(|| invalid_path(output))?);
    let temporary = directory.join(format!(".rufa-fit-collection-{}.tmp", uuid::Uuid::new_v4()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .map_err(io_issue)?;
    let result = file
        .write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(io_issue);
    drop(file);
    // Publish the complete staged bytes without replacing an existing destination.
    let result = result
        .and_then(|()| check_cancelled(cancellation, output))
        .and_then(|()| publish(&temporary, &path).map_err(io_issue));
    let _ = fs::remove_file(temporary);
    result
}

#[cfg(windows)]
fn publish(staged: &Path, destination: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_WRITE_THROUGH, MoveFileExW};

    let wide = |path: &Path| -> std::io::Result<Vec<u16>> {
        let mut units: Vec<_> = path.as_os_str().encode_wide().collect();
        if units.contains(&0) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "The output path contains NUL.",
            ));
        }
        units.push(0);
        Ok(units)
    };
    let staged = wide(staged)?;
    let destination = wide(destination)?;
    // Both paths point into the resolved destination directory. No replace flag is set.
    if unsafe {
        MoveFileExW(
            staged.as_ptr(),
            destination.as_ptr(),
            MOVEFILE_WRITE_THROUGH,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(windows))]
fn publish(staged: &Path, destination: &Path) -> std::io::Result<()> {
    fs::hard_link(staged, destination)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancellation_before_collection_publication_removes_staging() {
        let work = std::env::temp_dir().join(format!("rufa-fit-backup-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&work).unwrap();
        let cancellation = CancellationToken::new();
        cancellation.cancel();
        for output in [
            CollectionOutput::Backup,
            CollectionOutput::Html,
            CollectionOutput::FitXml,
        ] {
            let destination = work.join(format!("report.{}", output.extension()));
            let result = write_new_collection_file(&destination, b"draft", output, &cancellation);
            assert_eq!(result.unwrap_err().code, "cancelled");
        }
        assert!(fs::read_dir(&work).unwrap().next().is_none());
        fs::remove_dir(work).unwrap();
    }
}
