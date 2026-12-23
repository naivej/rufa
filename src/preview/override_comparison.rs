//! Compare the Attribute Editor switch without changing Pyfa or publishing
//! a revision whose later edits or saves would lose the committed overrides.

use std::{collections::BTreeMap, sync::Arc};

use schemars::JsonSchema;
use serde::Serialize;
use tokio_util::sync::CancellationToken;

use super::{
    ComparisonMetrics, Issue, Preview, ScheduledPilot, check_capture_cancelled, content_hash,
    market_overrides::StoredItem,
    model::{SETTINGS, Settings},
    profile_storage,
};
use crate::{Fit, Pilot, TypeId, refine_data::AttributeValue};

#[derive(Serialize, JsonSchema)]
pub struct AttributeOverrideComparison {
    pub profile: u64,
    pub fit_id: u64,
    pub title: String,
    pub pilot_id: u64,
    pub pilot_name: String,
    pub pilot: Pilot,
    pub settings: Settings,
    pub settings_files: BTreeMap<String, Option<String>>,
    pub overrides: Vec<ComparedAttribute>,
    /// Ordinary fitted values with the saved changes switched off.
    #[schemars(with = "crate::Evaluation")]
    pub disabled: Arc<ComparisonMetrics>,
    /// The same fit, settings and pilot with the saved changes switched on.
    #[schemars(with = "crate::Evaluation")]
    pub enabled: Arc<ComparisonMetrics>,
}

#[derive(Serialize, JsonSchema)]
pub struct ComparedAttribute {
    pub type_id: TypeId,
    pub attribute_id: u32,
    pub name: Arc<str>,
    pub base_value: f64,
    pub value: f64,
    /// Number of fitted modules or loaded charges of this type.
    pub fitted_count: usize,
}

impl Preview {
    fn compare_values(
        &self,
        fit: &Fit,
        items: Vec<StoredItem>,
    ) -> Result<(Vec<ComparedAttribute>, Vec<AttributeValue>), Issue> {
        let mut rows = Vec::new();
        let mut changes = Vec::new();
        for item in items {
            let type_id = item.id;
            let fitted_count = fit
                .modules
                .iter()
                .filter(|m| m.type_id == type_id || m.charge_type_id == Some(type_id))
                .count();
            for (attribute_id, value) in item.values {
                let Some((name, Some(base_value))) = self
                    .attributes
                    .override_base(type_id, attribute_id)
                    .filter(|_| {
                        matches!(
                            (type_id, attribute_id),
                            (499, 30 | 50) | (439, 50) | (438, 30) | (210, 117)
                        )
                    })
                else {
                    return Err(Issue::new(
                        "unsupported_attribute_override",
                        "attribute_overrides",
                        format!(
                            "Cannot compare saved attribute {attribute_id} on type {type_id}. Inspect the committed rows with read_attribute_overrides. This comparison covers launcher CPU and power, 1MN Afterburner I CPU, 1MN Afterburner II power and Scourge Light Missile kinetic damage."
                        ),
                        false,
                    ));
                };
                if !(0.0..=f64::from(u32::MAX)).contains(&value) {
                    return Err(Issue::new(
                        "unsupported_attribute_override",
                        "attribute_overrides",
                        format!(
                            "Saved attribute {attribute_id} on type {type_id} is outside the comparison range of 0 to 4294967295."
                        ),
                        false,
                    ));
                }
                if fitted_count > 0 && value != base_value {
                    changes.push((type_id, attribute_id, value));
                }
                rows.push(ComparedAttribute {
                    type_id,
                    attribute_id,
                    name,
                    base_value,
                    value,
                    fitted_count,
                });
            }
        }
        Ok((rows, changes))
    }

    pub async fn compare_attribute_overrides(
        self: &Arc<Self>,
        profile: u64,
        fit_id: u64,
        cancellation: &CancellationToken,
    ) -> Result<AttributeOverrideComparison, Issue> {
        check_capture_cancelled(Some(cancellation))?;
        let permit = self.saved_capture_permit()?;
        let attachment = self.profiles()?.get(profile)?;
        let token = cancellation.clone();
        let snapshot = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            check_capture_cancelled(Some(&token))?;
            attachment.with_settings(None, || {
                attachment
                    .read_snapshot(|db| profile_storage::override_comparison(db, fit_id, token))
            })
        })
        .await
        .map_err(|_| Issue::new("read_failed", "profile", "The fit reader stopped.", true))?;
        check_capture_cancelled(Some(cancellation))?;
        let ((loaded, items), settings) = snapshot?;
        let scenario = SETTINGS.scenario(loaded.pilot);
        self.engine
            .check_captured_fitting(&loaded.fit, &scenario)
            .map_err(Issue::from)?;
        let (overrides, values) = self.compare_values(&loaded.fit, items)?;
        let scenario = Arc::new(scenario);
        let pilot = ScheduledPilot::Saved {
            scenario_hash: content_hash(&*scenario, "scenario")?.into(),
            scenario: scenario.clone(),
        };
        let (disabled, enabled) = self
            .scheduler
            .evaluate_overrides(
                self.engine.clone(),
                Arc::new(loaded.fit),
                pilot,
                values,
                cancellation,
            )
            .await?;
        Ok(AttributeOverrideComparison {
            profile,
            fit_id,
            title: loaded.title,
            pilot_id: loaded.pilot_id,
            pilot_name: loaded.pilot_name,
            pilot: scenario.pilot.clone(),
            settings: SETTINGS,
            settings_files: settings.files,
            overrides,
            disabled,
            enabled,
        })
    }
}
