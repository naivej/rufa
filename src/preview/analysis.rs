//! Request-scoped comparisons. Import and edit without publishing revisions.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::Arc};
use tokio_util::sync::CancellationToken;

use super::{
    Change, ComparisonMetrics, ComparisonRequest, FitEdit, Implementation, Issue, LOCAL_SETTINGS,
    MAX_EDITS, MAX_EFT_BYTES, MAX_EFT_LINES, MAX_IMPORTS, MAX_VARIANTS, PILOTS, PilotPreset,
    Preview, Revision, RevisionOrigin, Settings, Variant, check_derive_cancellation, check_length,
    eft, implementation,
};

pub(super) const MAX_VIEWS: usize = 3;
pub(super) const MAX_CELLS: usize = MAX_VARIANTS * PILOTS.len() * MAX_VIEWS;
pub(super) const MAX_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AnalyzeFits {
    /// Name every source when comparing multiple inputs. A lone source defaults to control.
    #[schemars(length(min = 1, max = MAX_IMPORTS))]
    sources: Vec<Source>,
    #[schemars(length(min = 1, max = PILOTS.len()), extend("uniqueItems" = true))]
    pilots: Vec<PilotPreset>,
    /// Defaults to fitting. A view ID defaults to its kind.
    #[serde(default = "default_views")]
    #[schemars(length(min = 1, max = MAX_VIEWS))]
    views: Vec<View>,
    /// Independent alternatives. A base must be a source ID. At most eight edits in total.
    #[serde(default)]
    #[schemars(length(max = MAX_VARIANTS))]
    branches: Vec<Branch>,
    /// Ordered subset of source and branch IDs. Omit for all sources then branches.
    #[schemars(length(min = 1, max = MAX_VARIANTS), extend("uniqueItems" = true))]
    compare: Option<Vec<String>>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(
    untagged,
    deny_unknown_fields,
    expecting = "Each entry in sources needs either eft or both workspace and revision. Only id may be added."
)]
enum Source {
    Eft {
        id: Option<String>,
        #[schemars(length(max = MAX_EFT_BYTES))]
        eft: String,
    },
    Revision {
        id: Option<String>,
        workspace: u64,
        revision: u64,
    },
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Branch {
    id: String,
    base: String,
    #[schemars(length(min = 1, max = MAX_EDITS))]
    edits: Vec<FitEdit>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, JsonSchema, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Field {
    Resources,
    PaperDps,
    PaperVolleyHp,
    Modules,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Fitting,
    Capacitor,
    FittedAmmunition,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(
    untagged,
    expecting = r#"In views use fitting, capacitor or fitted_ammunition. For a projection use {"kind":"fitting","fields":["paper_dps"]}. Only fitting accepts fields (resources, paper_dps, paper_volley_hp, modules)."#
)]
enum View {
    Name(Kind),
    Options(Options),
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Options {
    Fitting {
        #[serde(default = "fitting_id")]
        id: String,
        #[schemars(length(min = 1, max = 4), extend("uniqueItems" = true))]
        #[serde(skip_serializing_if = "Option::is_none")]
        fields: Option<Vec<Field>>,
    },
    Capacitor {
        #[serde(default = "capacitor_id")]
        id: String,
        #[serde(default)]
        factor_reload: bool,
    },
    FittedAmmunition {
        #[serde(default = "fitted_ammunition_id")]
        id: String,
        #[serde(default)]
        include_modifiers: bool,
    },
}

fn fitting_id() -> String {
    "fitting".into()
}

fn capacitor_id() -> String {
    "capacitor".into()
}

fn fitted_ammunition_id() -> String {
    "fitted_ammunition".into()
}

fn default_views() -> Vec<View> {
    vec![View::Name(Kind::Fitting)]
}

impl View {
    fn resolve(self) -> Options {
        match self {
            Self::Options(options) => options,
            Self::Name(Kind::Fitting) => Options::Fitting {
                id: fitting_id(),
                fields: None,
            },
            Self::Name(Kind::Capacitor) => Options::Capacitor {
                id: capacitor_id(),
                factor_reload: false,
            },
            Self::Name(Kind::FittedAmmunition) => Options::FittedAmmunition {
                id: fitted_ammunition_id(),
                include_modifiers: false,
            },
        }
    }
}

impl Options {
    fn id(&self) -> &str {
        match self {
            Self::Fitting { id, .. }
            | Self::Capacitor { id, .. }
            | Self::FittedAmmunition { id, .. } => id,
        }
    }
    fn metrics(&self) -> ComparisonRequest {
        match *self {
            Self::Fitting { .. } => ComparisonRequest::Fitting,
            Self::Capacitor { factor_reload, .. } => ComparisonRequest::Capacitor {
                factor_reload,
                trace: None,
                spool: None,
                projected_modules: Vec::new(),
            },
            Self::FittedAmmunition {
                include_modifiers, ..
            } => ComparisonRequest::FittedAmmunition { include_modifiers },
        }
    }
}

// Complete JSON report, already encoded within the advertised byte limit.
#[derive(Debug, JsonSchema)]
#[schemars(transparent)]
pub struct Analysis(#[schemars(with = "Report")] String);

impl Analysis {
    pub fn into_json(self) -> String {
        self.0
    }
}

#[derive(Serialize, JsonSchema)]
#[schemars(inline)]
struct Report {
    implementation: Implementation,
    pyfa_oracle_source_sha256: &'static str,
    fits: Vec<FitOutcome>,
    views: Vec<Options>,
    counts: Counts,
    cells: Vec<Cell>,
}

#[derive(Debug, Clone, Copy, Serialize, JsonSchema)]
struct SourceRevision {
    workspace: u64,
    revision: u64,
}

#[derive(Debug, Serialize, JsonSchema)]
struct FitOutcome {
    id: String,
    /// Requested workspace revision. Inline EFT and temporary branches have no stored revision.
    #[serde(skip_serializing_if = "Option::is_none")]
    source_revision: Option<SourceRevision>,
    #[serde(skip_serializing_if = "Option::is_none")]
    base: Option<String>,
    #[serde(flatten)]
    result: Prepared,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(tag = "outcome", rename_all = "snake_case")]
enum Prepared {
    Ready {
        ship_type_id: u32,
        origin: RevisionOrigin,
        #[serde(skip_serializing_if = "Option::is_none")]
        eft_rack_observations: Option<Arc<super::EftRackObservations>>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        changes: Vec<Change>,
        #[serde(skip_serializing_if = "<[Issue]>::is_empty")]
        issues: Arc<[Issue]>,
        #[serde(skip_serializing_if = "<[Issue]>::is_empty")]
        warnings: Arc<[Issue]>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        fitting_diagnostics: Vec<Issue>,
    },
    Failed {
        issue: Issue,
    },
    Skipped {
        blocked_by: String,
    },
}

#[derive(Debug, Default, Serialize, JsonSchema)]
struct Counts {
    complete: usize,
    failed: usize,
    skipped: usize,
}

#[derive(Debug, Serialize, JsonSchema)]
struct Cell {
    fit: String,
    pilot: PilotPreset,
    view: String,
    #[serde(flatten)]
    result: Measurement,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(tag = "outcome", rename_all = "snake_case")]
enum Measurement {
    Complete {
        settings: Settings,
        #[serde(skip_serializing_if = "Option::is_none")]
        saved_pilot_revision: Option<String>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        fitting_diagnostics: Vec<Issue>,
        #[serde(skip_serializing_if = "Option::is_none")]
        reactive_armor_pattern: Option<super::ReactiveArmorPattern>,
        metrics: Values,
    },
    Failed {
        issue: Issue,
    },
    Skipped {
        blocked_by: String,
    },
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(untagged)]
enum Values {
    Full(#[schemars(schema_with = "full_values")] Arc<ComparisonMetrics>),
    Selected(Box<Selected>),
}

// Full values share the cached result, but only these three shapes are reachable here.
fn full_values(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({"anyOf":[
        generator.subschema_for::<crate::Evaluation>(),
        generator.subschema_for::<crate::CapacitorEvaluation>(),
        generator.subschema_for::<crate::refine_fitted_ammunition::FittedAmmunitionEvaluation>()
    ]})
}

#[derive(Debug, Serialize, JsonSchema)]
struct Selected {
    missing_skills: BTreeMap<crate::TypeId, [u8; 2]>,
    fitting_issues: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    resources: Option<BTreeMap<crate::Resource, [f64; 2]>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    paper_dps: Option<crate::Damage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    paper_volley_hp: Option<crate::Damage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    modules: Option<Vec<crate::ResolvedModule>>,
}

impl Options {
    fn project(&self, metrics: Arc<ComparisonMetrics>) -> Values {
        if let (
            Self::Fitting {
                fields: Some(fields),
                ..
            },
            ComparisonMetrics::Fitting(fit),
        ) = (self, metrics.as_ref())
        {
            Values::Selected(Box::new(Selected {
                missing_skills: fit.missing_skills.clone(),
                fitting_issues: fit.fitting_issues.clone(),
                resources: fields
                    .contains(&Field::Resources)
                    .then(|| fit.resources.clone()),
                paper_dps: fields.contains(&Field::PaperDps).then_some(fit.paper_dps),
                paper_volley_hp: fields
                    .contains(&Field::PaperVolleyHp)
                    .then_some(fit.paper_volley_hp),
                modules: fields
                    .contains(&Field::Modules)
                    .then(|| fit.modules.clone()),
            }))
        } else {
            Values::Full(metrics)
        }
    }
}

fn invalid(field: impl Into<String>, detail: impl Into<String>) -> Issue {
    Issue::new("invalid_analysis", field, detail, false)
}

fn unique<T: PartialEq>(field: &str, items: &[T]) -> Result<(), Issue> {
    if let Some(i) = (0..items.len()).find(|&i| items[..i].contains(&items[i])) {
        return Err(invalid(
            format!("{field}[{i}]"),
            "Each entry must be unique.",
        ));
    }
    Ok(())
}

fn check_id(field: &str, id: &str) -> Result<(), Issue> {
    if id.trim().is_empty() || id.len() > 64 {
        return Err(invalid(field, "Use a nonblank ID up to 64 UTF-8 bytes."));
    }
    Ok(())
}

struct Plan {
    ids: Vec<String>,
    selected: Vec<usize>,
    parents: Vec<usize>,
    views: Vec<Options>,
}

impl Plan {
    fn validate(request: &mut AnalyzeFits) -> Result<Self, Issue> {
        check_length("sources", request.sources.len(), MAX_IMPORTS)?;
        check_length("pilots", request.pilots.len(), PILOTS.len())?;
        unique("pilots", &request.pilots)?;
        check_length("views", request.views.len(), MAX_VIEWS)?;
        let views: Vec<_> = std::mem::take(&mut request.views)
            .into_iter()
            .map(View::resolve)
            .collect();
        for (i, v) in views.iter().enumerate() {
            check_id(&format!("views[{i}].id"), v.id())?;
            if let Options::Fitting {
                fields: Some(fields),
                ..
            } = v
            {
                let field = format!("views[{i}].fields");
                check_length(&field, fields.len(), 4)?;
                unique(&field, fields)?;
            }
        }
        unique("views", &views.iter().map(Options::id).collect::<Vec<_>>())?;
        let mut ids = Vec::new();
        for (i, source) in request.sources.iter().enumerate() {
            let id = match source {
                Source::Eft { id, eft: raw } => {
                    if raw.len() > MAX_EFT_BYTES
                        || eft::lines(raw).take(MAX_EFT_LINES + 1).count() > MAX_EFT_LINES
                    {
                        return Err(Issue::new(
                            "resource_limit",
                            format!("sources[{i}].eft"),
                            format!(
                                "Each fit can use up to {MAX_EFT_BYTES} bytes and {MAX_EFT_LINES} lines."
                            ),
                            false,
                        ));
                    }
                    id
                }
                Source::Revision { id, .. } => id,
            };
            let field = format!("sources[{i}].id");
            if id.is_none() && request.sources.len() > 1 {
                return Err(invalid(
                    field,
                    "Name every source when supplying more than one.",
                ));
            }
            let id = id.as_deref().unwrap_or("control");
            check_id(&field, id)?;
            if ids.iter().any(|other| other == id) {
                return Err(invalid(field, "Use a unique source ID."));
            }
            ids.push(id.to_owned());
        }
        if !request.branches.is_empty() {
            check_length("branches", request.branches.len(), MAX_VARIANTS)?;
        }
        let mut parents = Vec::new();
        let mut edits = 0;
        for (i, b) in request.branches.iter().enumerate() {
            let field = format!("branches[{i}].id");
            check_id(&field, &b.id)?;
            if ids.contains(&b.id) {
                return Err(invalid(
                    field,
                    "Use a unique ID across sources and branches.",
                ));
            }
            edits += b.edits.len();
            check_length(&format!("branches[{i}].edits"), b.edits.len(), MAX_EDITS)?;
            parents.push(
                ids[..request.sources.len()]
                    .iter()
                    .position(|id| *id == b.base)
                    .ok_or_else(|| {
                        invalid(
                            format!("branches[{i}].base"),
                            "Choose an input source ID. Branches cannot depend on other branches.",
                        )
                    })?,
            );
            ids.push(b.id.clone());
        }
        if edits > MAX_EDITS {
            return Err(invalid(
                "branches",
                format!("Split alternatives across calls with at most {MAX_EDITS} total edits."),
            ));
        }
        let selected = if let Some(order) = &request.compare {
            check_length("compare", order.len(), MAX_VARIANTS)?;
            unique("compare", order)?;
            order
                .iter()
                .enumerate()
                .map(|(i, name)| {
                    ids.iter().position(|id| id == name).ok_or_else(|| {
                        invalid(format!("compare[{i}]"), "Choose a source or branch ID.")
                    })
                })
                .collect::<Result<Vec<_>, _>>()?
        } else {
            if ids.len() > MAX_VARIANTS {
                return Err(invalid(
                    "compare",
                    format!("Select up to {MAX_VARIANTS} fits with compare or split the request."),
                ));
            }
            (0..ids.len()).collect()
        };
        Ok(Self {
            ids,
            selected,
            parents,
            views,
        })
    }
}

// Hold Arcs outside the workspace lock. Temporary inputs never enter Workspaces.
enum Input {
    Eft(String),
    Pinned(SourceRevision, Result<Arc<Revision>, Issue>),
}

#[derive(Default)]
struct Notes {
    racks: Option<Arc<super::EftRackObservations>>,
    changes: Vec<Change>,
    warnings: Vec<Issue>,
    diagnostics: Vec<Issue>,
}

type Ready = (Arc<Revision>, Notes);

impl Preview {
    async fn prepare_source(
        &self,
        input: Input,
        index: usize,
        cancel: &CancellationToken,
    ) -> Result<Ready, Issue> {
        match input {
            Input::Pinned(_, input) => Ok((input?, Notes::default())),
            Input::Eft(raw) => {
                let field = format!("sources[{index}].eft");
                let parsed = self.parse_eft(raw.into(), &field);
                let saved = self.complete_import(parsed, &field, cancel).await?;
                Ok((
                    Arc::new(saved.revision),
                    Notes {
                        racks: saved.eft_rack_observations,
                        diagnostics: saved.diagnostics,
                        ..Default::default()
                    },
                ))
            }
        }
    }

    pub async fn analyze(
        &self,
        mut request: AnalyzeFits,
        cancel: &CancellationToken,
    ) -> Result<Analysis, Issue> {
        let plan = Plan::validate(&mut request)?;
        let _permit = self.comparisons.try_acquire().map_err(|_| {
            Issue::new(
                "resource_limit",
                "sources",
                "Wait for an active comparison to finish.",
                true,
            )
        })?;
        let inputs = {
            let ws = self.lock()?;
            request
                .sources
                .into_iter()
                .enumerate()
                .map(|(i, source)| match source {
                    Source::Eft { eft, .. } => Input::Eft(eft),
                    Source::Revision {
                        workspace,
                        revision,
                        ..
                    } => Input::Pinned(
                        SourceRevision {
                            workspace,
                            revision,
                        },
                        ws.revision(workspace, revision, &format!("sources[{i}].revision")),
                    ),
                })
                .collect::<Vec<_>>()
        };
        let mut revisions = Vec::new();
        let mut fits = Vec::new();
        for (i, input) in inputs.into_iter().enumerate() {
            check_derive_cancellation(cancel, "sources")?;
            let source_revision = match &input {
                Input::Pinned(reference, _) => Some(*reference),
                Input::Eft(_) => None,
            };
            let ready = self.prepare_source(input, i, cancel).await;
            let (rev, result) = describe(ready);
            revisions.push(rev);
            fits.push(FitOutcome {
                id: plan.ids[i].clone(),
                source_revision,
                base: None,
                result,
            });
        }
        for (i, b) in request.branches.into_iter().enumerate() {
            check_derive_cancellation(cancel, "branches")?;
            let (rev, result) = if let Some(parent) = &revisions[plan.parents[i]] {
                let ready = self
                    .prepare_edit(parent, None, true, b.edits, cancel)
                    .await
                    .map_err(|mut issue| {
                        issue.field = format!("branches[{i}].{}", issue.field);
                        issue
                    })
                    .map(|edit| {
                        (
                            edit.updated.map(Arc::new).unwrap_or_else(|| parent.clone()),
                            Notes {
                                racks: None,
                                changes: edit.changes,
                                warnings: edit.warnings,
                                diagnostics: Vec::new(),
                            },
                        )
                    });
                describe(ready)
            } else {
                (
                    None,
                    Prepared::Skipped {
                        blocked_by: b.base.clone(),
                    },
                )
            };
            revisions.push(rev);
            fits.push(FitOutcome {
                id: b.id,
                source_revision: None,
                base: Some(b.base),
                result,
            });
        }

        let pilots = &request.pilots;
        let views = &plan.views;
        let size = plan.selected.len() * pilots.len() * views.len();
        let pending = (0..size).map(|i| {
            let fit = plan.selected[i / views.len() / pilots.len()];
            let pilot = pilots[i / views.len() % pilots.len()];
            let view = &views[i % views.len()];
            let input = &fits[fit];
            let revision = revisions[fit].as_deref();
            async move {
                check_derive_cancellation(cancel, "sources")?;
                let result = match revision {
                    Some(r) => self.measure_view(r, pilot, view, cancel).await,
                    None => Measurement::Skipped {
                        blocked_by: match &input.result {
                            Prepared::Skipped { blocked_by } => blocked_by.clone(),
                            _ => input.id.clone(),
                        },
                    },
                };
                check_derive_cancellation(cancel, "sources")?;
                Ok(Cell {
                    fit: input.id.clone(),
                    pilot,
                    view: view.id().to_owned(),
                    result,
                })
            }
        });
        let cells = self.ordered_variants(pending).await?;
        let mut counts = Counts::default();
        for cell in &cells {
            match cell.result {
                Measurement::Complete { .. } => counts.complete += 1,
                Measurement::Failed { .. } => counts.failed += 1,
                Measurement::Skipped { .. } => counts.skipped += 1,
            }
        }
        let analysis = Report {
            pyfa_oracle_source_sha256: crate::PYFA_ORACLE_SOURCE_SHA256,
            implementation: Implementation {
                coverage: "Fitting, fitted ammunition and capacitor within each view's qualified scope",
                ..implementation()
            },
            fits,
            views: plan.views,
            counts,
            cells,
        };
        encode(&analysis).map(Analysis)
    }

    async fn measure_view(
        &self,
        input: &Revision,
        pilot: PilotPreset,
        view: &Options,
        cancel: &CancellationToken,
    ) -> Measurement {
        // The legacy preset engine covers Kestrels. Other local hulls use
        // the same settings and restrictions as an explicit candidate.
        if matches!(view, Options::Fitting { .. })
            && !input.has_captured_context()
            && input.fit.ship_type_id != crate::refine_data::KESTREL
            && let Some(scenario) = pilot.known_scenario(LOCAL_SETTINGS)
        {
            return match self.local_preset(input, scenario.pilot, cancel).await {
                Ok(fit) => Measurement::Complete {
                    settings: LOCAL_SETTINGS,
                    saved_pilot_revision: None,
                    fitting_diagnostics: fit.fitting_diagnostics,
                    reactive_armor_pattern: fit.reactive_armor_pattern,
                    metrics: view.project(fit.metrics),
                },
                Err(issue) => Measurement::Failed { issue },
            };
        }
        match self.measure(input, pilot, &view.metrics(), cancel).await {
            Ok(Variant::Complete {
                fitting_diagnostics,
                settings,
                saved_pilot_revision,
                metrics,
                ..
            }) => {
                let settings = settings.unwrap_or_else(|| match view {
                    Options::Capacitor { factor_reload, .. } => Settings {
                        factor_reload: *factor_reload,
                        ..LOCAL_SETTINGS
                    },
                    Options::FittedAmmunition { .. } if input.has_captured_context() => {
                        input.fitting_settings(pilot)
                    }
                    _ => LOCAL_SETTINGS,
                });
                Measurement::Complete {
                    settings,
                    saved_pilot_revision,
                    fitting_diagnostics,
                    reactive_armor_pattern: None,
                    metrics: view.project(metrics),
                }
            }
            Ok(Variant::Failed { issue, .. }) | Err(issue) => Measurement::Failed { issue },
        }
    }
}

fn describe(ready: Result<Ready, Issue>) -> (Option<Arc<Revision>>, Prepared) {
    match ready {
        Ok((revision, notes)) => {
            let output = Prepared::Ready {
                ship_type_id: revision.fit.ship_type_id,
                origin: revision.origin(),
                eft_rack_observations: notes.racks,
                changes: notes.changes,
                warnings: if notes.warnings.is_empty() {
                    revision.import_warnings.clone()
                } else {
                    revision
                        .import_warnings
                        .iter()
                        .cloned()
                        .chain(notes.warnings)
                        .collect()
                },
                issues: revision.import_issues.clone(),
                fitting_diagnostics: notes.diagnostics,
            };
            (Some(revision), output)
        }
        Err(issue) => (None, Prepared::Failed { issue }),
    }
}

// Keep the bytes we check. Once the cap is reached no partial report is returned.
fn encode(report: &impl Serialize) -> Result<String, Issue> {
    let mut budget = Budget(Vec::new());
    serde_json::to_writer(&mut budget, report).map_err(|_| {
        Issue::new(
            "resource_limit",
            "compare",
            "Select fewer fits or views, or project fitting fields to reduce response bytes.",
            false,
        )
    })?;
    Ok(String::from_utf8(budget.0).expect("serde_json writes UTF-8"))
}

struct Budget(Vec<u8>);

impl std::io::Write for Budget {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() > MAX_BYTES - self.0.len() {
            return Err(std::io::Error::other("response too large"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_reports_charge_utf8_and_json_escapes_before_publishing() {
        for symbol in ["a", "é", "🚀", "\\", "\n", "\0"] {
            let cost = serde_json::to_string(symbol).unwrap().len() - 2;
            let mut body = symbol.repeat((MAX_BYTES - 2) / cost);
            body.push_str(&"x".repeat((MAX_BYTES - 2) % cost));
            let exact = encode(&body).unwrap();
            assert_eq!(exact.len(), MAX_BYTES);
            assert_eq!(serde_json::from_str::<String>(&exact).unwrap(), body);
            body.push('a');
            assert_eq!(encode(&body).unwrap_err().code, "resource_limit");
        }
    }
}
