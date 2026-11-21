//! Emit Pyfa's saved damage and target profile clipboard formats.
use rusqlite::{Connection, Row};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use super::{
    CombatProfileKind, Issue, Preview,
    eft::is_pyfa_whitespace,
    fit_files::MAX_FILE_BYTES,
    profile_storage::{combat_target, combat_weights, db_error},
};

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExportCombatProfiles {
    pub profile: u64,
    pub kind: CombatProfileKind,
}

#[derive(Serialize, JsonSchema)]
pub struct ExportedCombatProfiles {
    pub entries: usize,
    pub text: String,
}

impl Preview {
    pub async fn export_combat_profiles(
        &self,
        request: ExportCombatProfiles,
        cancellation: CancellationToken,
    ) -> Result<ExportedCombatProfiles, Issue> {
        let attachment = self.profiles()?.get(request.profile)?;
        tokio::task::spawn_blocking(move || {
            check_cancelled(&cancellation)?;
            let result = attachment.read_snapshot(|db| export(db, request.kind, &cancellation));
            check_cancelled(&cancellation)?;
            result
        })
        .await
        .map_err(|_| {
            Issue::new(
                "export_failed",
                "profile",
                "The combat profile export worker stopped.",
                true,
            )
        })?
    }
}

fn limit() -> Issue {
    Issue::new(
        "resource_limit",
        "profile",
        "The complete combat profile text exceeds 64 KiB. Use browse_combat_profiles to read pages.",
        false,
    )
}

fn check_cancelled(token: &CancellationToken) -> Result<(), Issue> {
    if token.is_cancelled() {
        return Err(Issue::new(
            "cancelled",
            "profile",
            "Combat profile export was cancelled.",
            true,
        ));
    }
    Ok(())
}

// Pyfa sorts by fullName and writes rawName. Only the first pipe can escape a
// bracket and a closing bracket before an opening bracket adds an empty category.
fn full_name(raw: &str) -> String {
    let raw = raw.trim_matches(is_pyfa_whitespace);
    let mut start = 0;
    let mut opens = raw.match_indices('[').peekable();
    let mut pipes = raw.match_indices('|').peekable();
    let mut key = String::new();
    for (end, _) in raw.match_indices(']') {
        while opens.next_if(|&(index, _)| index < start).is_some() {}
        let Some(&(open, _)) = opens.peek() else {
            break;
        };
        while pipes.next_if(|&(index, _)| index < start).is_some() {}
        if pipes.peek().is_some_and(|&(pipe, _)| pipe + 1 == open) {
            start += raw[start..].chars().next().unwrap().len_utf8();
            break;
        }
        key.push('[');
        if open < end {
            key.push_str(&raw[open + 1..end]);
        }
        key.push(']');
        start = raw.len() - raw[end + 1..].trim_start_matches(is_pyfa_whitespace).len();
    }
    key.push_str(&raw[start..]);
    key
}

fn export(
    db: &Connection,
    kind: CombatProfileKind,
    cancellation: &CancellationToken,
) -> Result<ExportedCombatProfiles, Issue> {
    let (table, columns, header) = match kind {
        CombatProfileKind::DamagePatterns => (
            "damagePatterns",
            "",
            "# DamageProfile = [name],[EM amount],[Thermal amount],[Kinetic amount],[Explosive amount]",
        ),
        CombatProfileKind::Targets => (
            "targetResists",
            ", maxVelocity, signatureRadius, radius, NULL",
            "# TargetProfile = [name],[EM %],[Thermal %],[Kinetic %],[Explosive %],[Max velocity m/s],[Signature radius m],[Radius m]",
        ),
    };
    let mut text = format!("# Exported from pyfa\n#\n# Values are in following format:\n{header}");
    // Guard the stored byte length before bringing a potentially huge name into Rust.
    // A valid 64 KiB UTF-8 string can occupy 128 KiB in a UTF-16 profile.
    // Reserved damage names can occupy an entire library. Filter them while SQLite
    // scans and let cancellation interrupt that scan even if it never yields a row.
    let filter = match kind {
        CombatProfileKind::DamagePatterns => {
            "WHERE CASE WHEN octet_length(name) <= 26 THEN name COLLATE BINARY NOT IN ('Uniform', 'Selected Ammo') ELSE 1 END"
        }
        CombatProfileKind::Targets => "",
    };
    let token = cancellation.clone();
    db.progress_handler(1000, Some(move || token.is_cancelled()))
        .map_err(db_error)?;
    let sql = format!("SELECT ID, CASE WHEN octet_length(name) <= ?1 THEN name END,
        coalesce(octet_length(name) > ?1, 0), emAmount, thermalAmount, kineticAmount, explosiveAmount
        {columns} FROM {table} {filter} ORDER BY ID");
    let mut statement = db.prepare(&sql).map_err(db_error)?;
    let mut rows = statement
        .query([(2 * MAX_FILE_BYTES) as i64])
        .map_err(db_error)?;
    let mut entries = Vec::new();
    let mut bytes = text.len();
    while let Some(row) = rows.next().map_err(db_error)? {
        check_cancelled(cancellation)?;
        if row.get::<_, bool>(2).map_err(db_error)? {
            return Err(limit());
        }
        let id: i64 = row.get(0).map_err(db_error)?;
        let invalid = || {
            Issue::new(
                "invalid_profile_values",
                "profile",
                format!(
                    "Saved combat profile {id} has a name or number unavailable for text export."
                ),
                false,
            )
        };
        let name: Option<String> = row.get(1).map_err(|_| invalid())?;
        let line = export_line(row, kind, name.as_deref().unwrap_or("None")).ok_or_else(invalid)?;
        bytes += line.len() + if entries.is_empty() { 2 } else { 1 };
        if bytes > MAX_FILE_BYTES {
            return Err(limit());
        }
        entries.push((full_name(name.as_deref().unwrap_or_default()), line));
    }
    entries.sort_by(|left, right| left.0.cmp(&right.0));
    if !entries.is_empty() {
        text.push('\n');
    }
    for (_, line) in &entries {
        text.push('\n');
        text.push_str(line);
    }
    Ok(ExportedCombatProfiles {
        entries: entries.len(),
        text,
    })
}

fn export_line(row: &Row<'_>, kind: CombatProfileKind, name: &str) -> Option<String> {
    match kind {
        CombatProfileKind::DamagePatterns => {
            let amounts = combat_weights(row, 3).ok()?;
            if !amounts.iter().all(|n| n.is_finite()) {
                return None;
            }
            // Python's %d truncates towards zero and emits an unsigned zero.
            let [em, thermal, kinetic, explosive] = amounts.map(|n| n.trunc() + 0.0);
            Some(format!(
                "DamageProfile = {name},{em:.0},{thermal:.0},{kinetic:.0},{explosive:.0}"
            ))
        }
        CombatProfileKind::Targets => {
            let target = combat_target(row, 3).ok()?;
            let [em, thermal, kinetic, explosive] = target.resistances.map(|n| n * 100.0);
            let speed = target.speed_m_per_s;
            let signature = target.signature_radius_m.unwrap_or(f64::INFINITY);
            let radius = target.radius_m;
            Some(format!(
                "TargetProfile = {name},{em:.1},{thermal:.1},{kinetic:.1},{explosive:.1},{speed:.1},{signature:.1},{radius:.1}"
            ))
        }
    }
}
