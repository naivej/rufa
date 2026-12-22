//! Self-contained HTML reports over effective revisions and saved collections.
use std::{fmt::Write, path::PathBuf, sync::Arc};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

use super::{
    Preview,
    fit_file_backup::{
        CollectionOutput, SavedCollectionFit, check_cancelled, collection_path,
        write_new_collection_file,
    },
    model::Issue,
};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HtmlReportMode {
    /// Saved ships and their escaped EFT in a self-contained document.
    Full,
    /// Escaped fit names and copyable Ship DNA.
    Minimal,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExportSavedHtml {
    /// Attached Pyfa profile handle.
    pub profile: u64,
    pub mode: HtmlReportMode,
    /// Optional absolute local path to a new file. Omit to return the document text.
    pub path: Option<PathBuf>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct SavedHtmlReport {
    pub profile: u64,
    pub mode: HtmlReportMode,
    /// IDs of the saved snapshots in collection order.
    pub fit_ids: Vec<i64>,
    pub text: Option<String>,
    pub path: Option<PathBuf>,
    pub bytes: usize,
    pub sha256: String,
}

impl Preview {
    pub async fn export_saved_html(
        self: &Arc<Self>,
        request: ExportSavedHtml,
        cancellation: &CancellationToken,
    ) -> Result<SavedHtmlReport, Issue> {
        let preview = self.clone();
        let cancellation = cancellation.clone();
        tokio::task::spawn_blocking(move || preview.render_saved_html(request, &cancellation))
            .await
            .map_err(|_| {
                Issue::new(
                    "html_report_failed",
                    "path",
                    "The report worker stopped. Check any requested destination before retrying.",
                    true,
                )
            })?
    }

    fn render_saved_html(
        &self,
        request: ExportSavedHtml,
        cancellation: &CancellationToken,
    ) -> Result<SavedHtmlReport, Issue> {
        let output = CollectionOutput::Html;
        let path = request
            .path
            .map(|path| collection_path(path, output))
            .transpose()?;
        let mut fits = self.read_saved_collection(request.profile, output, cancellation)?;
        fits.sort_by_key(|entry| (self.catalog.export_name(entry.fit.ship_type_id), entry.id));
        let text = self.render_collection(&fits, request.mode, cancellation)?;
        check_cancelled(cancellation, output)?;
        let bytes = text.len();
        let sha256 = format!("{:x}", Sha256::digest(text.as_bytes()));
        let text = if let Some(path) = &path {
            write_new_collection_file(path, text.as_bytes(), output, cancellation)?;
            None
        } else {
            Some(text)
        };
        Ok(SavedHtmlReport {
            profile: request.profile,
            mode: request.mode,
            fit_ids: fits.into_iter().map(|entry| entry.id).collect(),
            text,
            path,
            bytes,
            sha256,
        })
    }

    fn render_collection(
        &self,
        fits: &[SavedCollectionFit],
        mode: HtmlReportMode,
        cancellation: &CancellationToken,
    ) -> Result<String, Issue> {
        let catalog = &self.catalog;
        let locale = self.locale();
        let lang = locale.text("en", "zh-CN");
        let heading = locale.text("Saved fittings", "已保存的装配");
        let mut text = format!(
            "<!doctype html>\n<html lang=\"{lang}\">\n<head><meta charset=\"utf-8\"><title>{heading}</title></head>\n<body>\n<h1>{heading}</h1>\n"
        );
        if !fits.is_empty() {
            // Both admitted hulls belong to the Frigate group in the pinned catalog.
            writeln!(
                text,
                "<section>\n<h2>{}</h2>",
                locale.text("Frigate", "护卫舰")
            )
            .unwrap();
            for ship in fits.chunk_by(|a, b| a.fit.ship_type_id == b.fit.ship_type_id) {
                let ship_name = escape(catalog.display_name(ship[0].fit.ship_type_id));
                writeln!(text, "<section>\n<h3>{ship_name}</h3>").unwrap();
                for entry in ship {
                    check_cancelled(cancellation, CollectionOutput::Html)?;
                    if entry.title.contains('\0') {
                        return Err(Issue::new(
                            "invalid_html_text",
                            "profile",
                            format!(
                                "Saved fit {} has a NUL character in its title. No HTML report was created.",
                                entry.id
                            ),
                            false,
                        ));
                    }
                    let title = escape(&entry.title);
                    let payload = match mode {
                        HtmlReportMode::Full => escape(&catalog.export_saved_collection_fit(
                            &entry.fit,
                            &entry.title,
                            entry.rack_rows,
                        )),
                        HtmlReportMode::Minimal => super::dna::export(
                            &entry.fit,
                            &entry.fit.modules,
                            self.engine.dna_charges(),
                        )?,
                    };
                    writeln!(
                        text,
                        "<article>\n<h4>{title}</h4>\n<pre>{payload}</pre>\n</article>"
                    )
                    .unwrap();
                    check_report_size(&text)?;
                }
                text.push_str("</section>\n");
            }
            text.push_str("</section>\n");
        }
        text.push_str("</body>\n</html>\n");
        check_report_size(&text)?;
        Ok(text)
    }
}

fn check_report_size(text: &str) -> Result<(), Issue> {
    if text.len() > 64 * 1024 {
        return Err(Issue::new(
            "resource_limit",
            "profile",
            "The HTML document exceeds 64 KiB. No HTML report was created.",
            false,
        ));
    }
    Ok(())
}

/// Escape text in both HTML text and quoted attribute contexts.
fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            '\r' => escaped.push_str("&#13;"),
            _ => escaped.push(c),
        }
    }
    escaped
}

pub(super) fn render(locale: crate::Locale, title: &str, eft: &str) -> Result<String, Issue> {
    // HTML parsers replace NUL with U+FFFD, silently changing the fit name.
    if title.contains('\0') || eft.contains('\0') {
        return Err(Issue::new(
            "invalid_html_text",
            "revision",
            "The fit contains a NUL character that HTML cannot preserve.",
            false,
        ));
    }
    let lang = locale.text("en", "zh-CN");
    let title = escape(title);
    let eft = escape(eft);
    Ok(format!(
        "<!doctype html>\n<html lang=\"{lang}\">\n<head><meta charset=\"utf-8\"><title>{title}</title></head>\n<body>\n<h1>{title}</h1>\n<pre>{eft}</pre>\n</body>\n</html>\n"
    ))
}

#[cfg(test)]
mod tests {
    use super::render;

    #[test]
    fn report_escapes_markup_in_title_and_eft() {
        let html = render(crate::Locale::En, "a<&\"'\r", "[Kestrel, </pre><script>]").unwrap();
        assert!(html.contains("<title>a&lt;&amp;&quot;&#39;&#13;</title>"));
        assert!(html.contains("<pre>[Kestrel, &lt;/pre&gt;&lt;script&gt;]</pre>"));
        assert!(!html.contains("<script>"));
    }

    #[test]
    fn chinese_report_escapes_user_text_without_translating_it() {
        let html = render(crate::Locale::ZhCn, "Shield & 护盾", "[茶隼级, </pre>]").unwrap();
        assert!(html.contains(r#"<html lang="zh-CN">"#));
        assert!(html.contains("<title>Shield &amp; 护盾</title>"));
        assert!(html.contains("<pre>[茶隼级, &lt;/pre&gt;]</pre>"));
    }

    #[test]
    fn report_rejects_nul_instead_of_changing_name() {
        assert!(render(crate::Locale::En, "name\0other", "fit").is_err());
    }
}
