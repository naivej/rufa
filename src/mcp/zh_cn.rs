//! Simplified Chinese presentation for the current MCP session.
//! Keep protocol names, schema keywords, examples, IDs and machine-readable values intact.
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock},
};

use rmcp::{
    handler::server::router::tool::ToolRouter,
    model::{CallToolResult, ContentBlock, JsonObject},
};
use serde::Deserialize;
use serde_json::Value;

pub(super) const INSTRUCTIONS: &str = include_str!("zh_cn/instructions.md");

#[derive(Deserialize)]
struct ToolText {
    title: String,
    description: String,
}

static TOOLS: LazyLock<HashMap<String, ToolText>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("zh_cn/tools.json")).expect("valid Chinese tool descriptions")
});
static FIELDS: LazyLock<HashMap<String, String>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("zh_cn/schema.json"))
        .expect("valid Chinese field descriptions")
});

pub(super) fn localize_tools<S>(router: &mut ToolRouter<S>) {
    for (name, route) in &mut router.map {
        let tool = &mut route.attr;
        if let Some(text) = TOOLS.get(name.as_ref()) {
            tool.title = Some(text.title.clone());
            tool.description = Some(text.description.as_str().into());
        }
        // rmcp caches schemas between routers. Never mutate another session's schema.
        localize_schema(Arc::make_mut(&mut tool.input_schema));
        if let Some(output) = &mut tool.output_schema {
            localize_schema(Arc::make_mut(output));
        }
    }
}

fn localize_schema(schema: &mut JsonObject) {
    if let Some(Value::String(text)) = schema.get_mut("description")
        && let Some(translation) = FIELDS.get(text)
    {
        text.clone_from(translation);
    }
    for (key, value) in schema {
        match (key.as_str(), value) {
            ("$defs" | "properties" | "patternProperties", Value::Object(properties)) => {
                for value in properties.values_mut() {
                    if let Value::Object(child) = value {
                        localize_schema(child);
                    }
                }
            }
            (
                "items" | "additionalProperties" | "not" | "if" | "then" | "else",
                Value::Object(child),
            ) => localize_schema(child),
            ("allOf" | "anyOf" | "oneOf" | "prefixItems", Value::Array(choices)) => {
                for value in choices {
                    if let Value::Object(child) = value {
                        localize_schema(child);
                    }
                }
            }
            _ => {}
        }
    }
}

// Retain the original diagnostic for exact values, limits and recovery instructions.
fn issue_hint(code: &str) -> &'static str {
    match code {
        "invalid_header" => "装配首行应为 [舰船名称, 装配名称]。",
        "unknown_ship" => "找不到舰船，请核对中英文全名。",
        "unsupported_ship" | "unsupported_hull" => "当前导入方式尚不支持该舰船。",
        "unknown_item" => "未识别该装备，请核对物品名和槽位。",
        "unknown_charge" => "未识别弹药，已跳过该弹药。",
        "incompatible_charge" => "弹药与装备不兼容。",
        "invalid_skill_text" => "请核对技能全名和等级，例如「射击学 V」。",
        "unknown_workspace" => "找不到工作区。重启服务或释放工作区后需要重新导入。",
        "unknown_revision" => "找不到此版本，请核对工作区和版本 ID。",
        "invalid_page" => "分页参数超出范围。",
        "invalid_text" => "请检查搜索词或输入长度。",
        "unknown_type" | "invalid_name" => "请核对物品名称或 type_id。",
        "unknown_profile" | "invalid_profile" | "profile_required" => {
            "请核对 attach_profile 返回的档案 ID。"
        }
        "cancelled" => "操作已取消。",
        "resource_limit" => "已达到资源限制。",
        "invalid_quantity" => "请检查数量。",
        "invalid_slot" => "请检查槽位类型和从 0 开始的实际位置。",
        "empty_slot" => "此槽位为空。请先核对装配版本和槽位。",
        "invalid_input" => "输入不符合此操作的要求，请检查下列字段。",
        "invalid_xml" => "无法读取装配 XML，请检查文档结构和必需字段。",
        "invalid_graph_samples" => "请检查图表采样点的数量、顺序和取值范围。",
        "invalid_file_path" => "请核对文件路径及文件类型。",
        "invalid_skill_type" => "请使用游戏数据库中的技能类型 ID。",
        "fitting_restriction" => "未满足装配限制，请核对装备兼容性和可用资源。",
        "missing_export_pilot" | "unsupported_export_pilot" => {
            "导出统计需要合适的驾驶员，如 all_0 或 all_5。"
        }
        "unsupported_export_fit" | "unsupported_export_origin" => {
            "此装配或来源不支持所选导出格式。"
        }
        "unsupported_capture_scope" | "unsupported_captured_fit" => {
            "当前装配或档案设置超出此捕获方式的支持范围。"
        }
        "unsupported_graph_fit" => "此图表不支持当前装配，请核对 describe_environment 的 graphs。",
        "unsupported_fleet_fit" => "此舰队组合暂不受支持，请核对 describe_environment 的 fleet。",
        "unsupported_pilot" => "所选驾驶员不适用于此项计算。",
        "fit_not_found" => "找不到指定的装配存档，请重新查询装配 ID。",
        "profile_busy" => "档案正在使用中，请等待当前操作完成。",
        "profile_changed" | "character_conflict" | "saved_revision_changed" => {
            "档案或版本已变更，请重新读取并核对后再操作。"
        }
        "outcome_unknown" => "操作结果尚未确认。先核对回执和当前状态，不要重复提交。",
        "permission_denied" => "当前没有执行此操作的权限。",
        "read_failed" => "读取失败，请检查数据来源与访问权限。",
        "desktop_busy" => "Pyfa 桌面正在处理其他请求。",
        "desktop_unavailable" => "未连接到可用的受管 Pyfa 桌面。",
        "desktop_mismatch" => "当前 Pyfa 桌面与登记的环境或请求状态不匹配。",
        "desktop_error" => "Pyfa 桌面操作失败，请先核对实际状态。",
        "desktop_presentation_unsupported" => "当前桌面不支持此显示操作。",
        "presentation_pending" => "桌面显示尚未确认，请分别核对保存回执与标签页。",
        "unsupported_charge" | "unsupported_item" | "unsupported_syntax" => {
            "当前导入方式不支持此项目或写法。"
        }
        "unsupported_export_option" => "请检查导出格式与所选选项是否兼容。",
        _ if code.starts_with("unsupported_") => {
            "当前版本不支持此操作或组合，请核对 describe_environment。"
        }
        _ if code.starts_with("esi_") => "请核对 EVE 连接状态和本次授权范围。",
        _ => "请查看以下诊断信息。",
    }
}

// A successful batch can still contain rejected fits, omitted modules or
// failed comparisons. Only touch an Issue's detail, never a user's fit text.
fn localize_issues(value: &mut Value) -> bool {
    match value {
        Value::Object(map) => {
            let mut changed = false;
            if let Some(code) = map.get("code").and_then(Value::as_str)
                && map.get("field").is_some_and(Value::is_string)
                && map.get("retryable").is_some_and(Value::is_boolean)
            {
                let hint = issue_hint(code);
                if let Some(Value::String(detail)) = map.get_mut("detail")
                    && !detail
                        .starts_with(|c: char| ('\u{3400}'..='\u{9fff}').contains(&c) || c == '“')
                {
                    *detail = format!("{hint} {detail}");
                    changed = true;
                }
            }
            for child in map.values_mut() {
                changed |= localize_issues(child);
            }
            changed
        }
        Value::Array(values) => {
            let mut changed = false;
            for child in values {
                changed |= localize_issues(child);
            }
            changed
        }
        _ => false,
    }
}

pub(super) fn localize_result(response: &mut CallToolResult) {
    let [ContentBlock::Text(message)] = response.content.as_mut_slice() else {
        return;
    };
    if let Some(value) = &mut response.structured_content {
        if localize_issues(value) {
            message.text = value.to_string();
        }
    } else if response.is_error == Some(true)
        && let Some(detail) = message
            .text
            .strip_prefix("failed to deserialize parameters: ")
    {
        message.text = format!("无法解析工具参数，请核对字段名和取值。{detail}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::Server;
    use serde_json::json;
    use std::collections::HashSet;

    fn has_chinese(text: &str) -> bool {
        text.chars().any(|c| ('\u{3400}'..='\u{9fff}').contains(&c))
    }

    // Walk the serialized schema independently of localize_schema so that new
    // schema shapes and stale/missing translations both fail the coverage test.
    fn translate_expected(value: &mut Value, fields: &mut HashSet<String>) {
        match value {
            Value::Object(object) => {
                for (key, child) in object {
                    if key == "description"
                        && let Value::String(english) = child
                    {
                        let chinese = FIELDS
                            .get(english)
                            .unwrap_or_else(|| panic!("Untranslated field: {english}"));
                        assert!(has_chinese(chinese), "{english} -> {chinese}");
                        fields.insert(std::mem::replace(english, chinese.clone()));
                    } else {
                        translate_expected(child, fields);
                    }
                }
            }
            Value::Array(children) => {
                for child in children {
                    translate_expected(child, fields);
                }
            }
            _ => {}
        }
    }

    #[test]
    fn translation_covers_all_routes_without_changing_the_protocol() {
        // Include even routes gated by operator settings, without credentials or a live server.
        let mut en = Server::tool_router(None, false);
        en.merge(Server::esi_router());
        en.merge(Server::esi_refresh_router());
        en.merge(Server::remembered_esi_router());
        let mut zh = en.clone();
        let before = en.list_all();
        localize_tools(&mut zh);
        let mut fields = HashSet::new();
        assert_eq!(before.len(), TOOLS.len());
        assert_eq!(before.len(), zh.list_all().len());
        for original in before {
            let name = original.name.as_ref();
            let text = TOOLS
                .get(name)
                .unwrap_or_else(|| panic!("Untranslated tool: {name}"));
            assert!(
                has_chinese(&text.title) && has_chinese(&text.description),
                "{name}"
            );
            let mut expected = serde_json::to_value(&original).unwrap();
            assert_eq!(
                expected,
                serde_json::to_value(en.get(name).unwrap()).unwrap(),
                "{name}"
            );
            for key in ["inputSchema", "outputSchema"] {
                if let Some(schema) = expected.get_mut(key) {
                    translate_expected(schema, &mut fields);
                }
            }
            expected["title"] = json!(text.title);
            expected["description"] = json!(text.description);
            let actual = serde_json::to_value(zh.get(name).unwrap()).unwrap();
            assert_eq!(actual, expected, "{name}");
        }
        assert_eq!(
            fields.len(),
            FIELDS.len(),
            "obsolete Chinese schema entries"
        );
    }

    #[test]
    fn diagnostics_preserve_user_text_and_codes_in_mixed_results() {
        let fit = json!({"title":"unknown_ship", "detail":"Kestrel", "code":"unknown_item"});
        let mut result = json!({"inputs":[fit, {"issues":[
            {"code":"unknown_item","field":"item","retryable":false,"detail":"My Module"},
            {"code":"ambiguous_type","field":"name","retryable":false,"detail":"请指定 type_id。"}
        ]}]});
        assert!(localize_issues(&mut result));
        assert_eq!(result["inputs"][0], fit);
        let issues = &result["inputs"][1]["issues"];
        assert_eq!(issues[0]["code"], "unknown_item");
        let detail = issues[0]["detail"].as_str().unwrap();
        assert!(has_chinese(detail) && detail.ends_with("My Module"));
        assert_eq!(issues[1]["detail"], "请指定 type_id。");
        assert!(!localize_issues(&mut result));
    }
}
