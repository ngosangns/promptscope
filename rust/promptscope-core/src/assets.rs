/// Schemas and the agent skill ship inside the binary, so `promptscope schema`
/// and `promptscope skill install` match the build without a data directory.
pub struct EmbeddedSchemas;

impl EmbeddedSchemas {
    pub fn text(name: &str) -> Option<&'static str> {
        Some(match name {
            "api" => include_str!("../../../schemas/v1/api.json"),
            "error" => include_str!("../../../schemas/v1/error.json"),
            "report" => include_str!("../../../schemas/v1/report.json"),
            "report-redacted" => include_str!("../../../schemas/v1/report-redacted.json"),
            "report-section" => include_str!("../../../schemas/v1/report-section.json"),
            "report-summary" => include_str!("../../../schemas/v1/report-summary.json"),
            "scan" => include_str!("../../../schemas/v1/scan.json"),
            "schema" => include_str!("../../../schemas/v1/schema.json"),
            "sessions-list" => include_str!("../../../schemas/v1/sessions-list.json"),
            "sessions-show" => include_str!("../../../schemas/v1/sessions-show.json"),
            "skill-check" => include_str!("../../../schemas/v1/skill-check.json"),
            "skill-install" => include_str!("../../../schemas/v1/skill-install.json"),
            "update" => include_str!("../../../schemas/v1/update.json"),
            "version" => include_str!("../../../schemas/v1/version.json"),
            "watch" => include_str!("../../../schemas/v1/watch.json"),
            _ => return None,
        })
    }
}

pub struct EmbeddedSkill;

impl EmbeddedSkill {
    pub const SKILL: &'static str = include_str!("../../../skills/promptscope/SKILL.md");

    pub fn files() -> Vec<(&'static str, &'static str)> {
        vec![("SKILL.md", Self::SKILL)]
    }
}
