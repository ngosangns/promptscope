use crate::models::{HeavyResult, McpMeasure, SkillMeasure, ToolMeasure};
use std::cmp::Ordering;

/// Total orders for arrays built from hashes. A sort on one field alone keeps
/// hash iteration order for ties, and that order changes between runs.
pub struct StableOrder;

fn tool_calls_cmp(left: &ToolMeasure, right: &ToolMeasure) -> Ordering {
    right
        .calls
        .cmp(&left.calls)
        .then_with(|| right.result_bytes.cmp(&left.result_bytes))
        .then_with(|| left.name.cmp(&right.name))
}

fn tool_weight_cmp(left: &ToolMeasure, right: &ToolMeasure) -> Ordering {
    (right.result_bytes + right.definition_bytes)
        .cmp(&(left.result_bytes + left.definition_bytes))
        .then_with(|| right.calls.cmp(&left.calls))
        .then_with(|| left.name.cmp(&right.name))
}

fn tool_results_cmp(left: &ToolMeasure, right: &ToolMeasure) -> Ordering {
    right
        .result_bytes
        .cmp(&left.result_bytes)
        .then_with(|| right.calls.cmp(&left.calls))
        .then_with(|| left.name.cmp(&right.name))
}

fn skill_catalog_cmp(left: &SkillMeasure, right: &SkillMeasure) -> Ordering {
    right
        .catalog_bytes
        .cmp(&left.catalog_bytes)
        .then_with(|| left.name.cmp(&right.name))
}

fn skill_reads_cmp(left: &SkillMeasure, right: &SkillMeasure) -> Ordering {
    right
        .read_count
        .cmp(&left.read_count)
        .then_with(|| right.catalog_bytes.cmp(&left.catalog_bytes))
        .then_with(|| left.name.cmp(&right.name))
}

impl StableOrder {
    pub fn tools_by_calls<T: IntoIterator<Item = ToolMeasure>>(tools: T) -> Vec<ToolMeasure> {
        let mut rows: Vec<ToolMeasure> = tools.into_iter().collect();
        rows.sort_by(tool_calls_cmp);
        rows
    }

    pub fn tools_by_weight<T: IntoIterator<Item = ToolMeasure>>(tools: T) -> Vec<ToolMeasure> {
        let mut rows: Vec<ToolMeasure> = tools.into_iter().collect();
        rows.sort_by(tool_weight_cmp);
        rows
    }

    pub fn tools_by_results<T: IntoIterator<Item = ToolMeasure>>(tools: T) -> Vec<ToolMeasure> {
        let mut rows: Vec<ToolMeasure> = tools.into_iter().collect();
        rows.sort_by(tool_results_cmp);
        rows
    }

    /// DSH keeps calls first and the name for the tie; definition size is not
    /// part of its order.
    pub fn tools_by_calls_name<T: IntoIterator<Item = ToolMeasure>>(tools: T) -> Vec<ToolMeasure> {
        let mut rows: Vec<ToolMeasure> = tools.into_iter().collect();
        rows.sort_by(|left, right| {
            right
                .calls
                .cmp(&left.calls)
                .then_with(|| left.name.cmp(&right.name))
        });
        rows
    }

    pub fn skills_by_catalog<T: IntoIterator<Item = SkillMeasure>>(skills: T) -> Vec<SkillMeasure> {
        let mut rows: Vec<SkillMeasure> = skills.into_iter().collect();
        rows.sort_by(skill_catalog_cmp);
        rows
    }

    pub fn skills_by_reads<T: IntoIterator<Item = SkillMeasure>>(skills: T) -> Vec<SkillMeasure> {
        let mut rows: Vec<SkillMeasure> = skills.into_iter().collect();
        rows.sort_by(skill_reads_cmp);
        rows
    }

    pub fn mcp_by_catalog<T: IntoIterator<Item = McpMeasure>>(rows: T) -> Vec<McpMeasure> {
        let mut rows: Vec<McpMeasure> = rows.into_iter().collect();
        rows.sort_by(|left, right| {
            right
                .catalog_bytes
                .cmp(&left.catalog_bytes)
                .then_with(|| left.name.cmp(&right.name))
        });
        rows
    }

    pub fn heavy(mut rows: Vec<(String, i64)>, limit: usize) -> Vec<HeavyResult> {
        rows.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(&right.0)));
        rows.into_iter()
            .take(limit)
            .enumerate()
            .map(|(index, (tool, bytes))| HeavyResult {
                rank: index as i64 + 1,
                tool,
                bytes,
            })
            .collect()
    }
}
