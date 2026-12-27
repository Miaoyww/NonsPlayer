use super::{ErrorCode, MusicResult};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AdapterSettingsDefinition {
    pub version: u32,
    pub fields: Vec<AdapterSettingField>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AdapterSettingField {
    pub key: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    pub schema: Value,
    pub default: Value,
    #[serde(default = "live")]
    pub apply: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    pub editor: AdapterSettingEditor,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AdapterSettingEditor {
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(default)]
    pub options: Vec<AdapterSettingOption>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(deny_unknown_fields)]
pub struct AdapterSettingOption {
    pub label: String,
    pub value: Value,
}

fn live() -> String {
    "live".into()
}

impl AdapterSettingsDefinition {
    pub fn validate(&self) -> MusicResult<()> {
        if self.version != 1 || self.fields.is_empty() || self.fields.len() > 64 {
            return Err(ErrorCode::InvalidData.into());
        }
        let mut keys = BTreeSet::new();
        for field in &self.fields {
            let key = &field.key;
            if key.is_empty()
                || key.len() > 64
                || !key
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
                || !keys.insert(key.as_str())
                || field.title.trim().is_empty()
                || field.title.len() > 128
                || field.description.len() > 1024
                || field.apply != "live"
                || field
                    .group
                    .as_ref()
                    .is_some_and(|group| group.is_empty() || group.len() > 128)
                || !field.schema.is_object()
            {
                return Err(ErrorCode::InvalidData.into());
            }
            field.editor.validate(field)?;
        }
        if serde_json::to_vec(
            &self
                .fields
                .iter()
                .map(|field| &field.default)
                .collect::<Vec<_>>(),
        )
        .map_err(|_| ErrorCode::InvalidData)?
        .len()
            > 64 * 1024
        {
            return Err(ErrorCode::InvalidData.into());
        }
        Ok(())
    }
}

impl AdapterSettingEditor {
    fn validate(&self, field: &AdapterSettingField) -> MusicResult<()> {
        let valid_type = match self.kind.as_str() {
            "text" | "textarea" | "color" => field.default.is_string(),
            "number" | "slider" => field.default.is_number(),
            "switch" => field.default.is_boolean(),
            "select" => !field.editor.options.is_empty(),
            "multiselect" => field.default.is_array(),
            _ => return Err(ErrorCode::InvalidData.into()),
        };
        if !valid_type
            || self
                .step
                .is_some_and(|step| !step.is_finite() || step <= 0.0)
        {
            return Err(ErrorCode::InvalidData.into());
        }
        if self.kind == "slider"
            && !matches!((self.min, self.max), (Some(min), Some(max)) if min.is_finite() && max.is_finite() && min < max)
        {
            return Err(ErrorCode::InvalidData.into());
        }
        if matches!(self.kind.as_str(), "select" | "multiselect")
            && (self.options.is_empty()
                || self.options.len() > 128
                || self
                    .options
                    .iter()
                    .any(|option| option.label.trim().is_empty()))
        {
            return Err(ErrorCode::InvalidData.into());
        }
        if self.kind == "select"
            && !self
                .options
                .iter()
                .any(|option| option.value == field.default)
        {
            return Err(ErrorCode::InvalidData.into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn definition(kind: &str, default: Value) -> AdapterSettingsDefinition {
        AdapterSettingsDefinition {
            version: 1,
            fields: vec![AdapterSettingField {
                key: "stream-lyrics".into(),
                title: "服务器歌词".into(),
                description: "优先读取服务器提供的歌词".into(),
                schema: json!({"type": match kind { "switch" => "boolean", _ => "string" }}),
                default,
                apply: "live".into(),
                group: None,
                editor: AdapterSettingEditor {
                    kind: kind.into(),
                    min: None,
                    max: None,
                    step: None,
                    unit: None,
                    options: vec![],
                },
            }],
        }
    }

    #[test]
    fn accepts_non_secret_generated_settings() {
        definition("switch", json!(true)).validate().unwrap();
    }

    #[test]
    fn rejects_secret_editor_and_invalid_default() {
        let mut secret = definition("switch", json!(true));
        secret.fields[0].editor.kind = "password".into();
        assert_eq!(secret.validate().unwrap_err().code, ErrorCode::InvalidData);
        let invalid = definition("switch", json!("yes"));
        assert_eq!(invalid.validate().unwrap_err().code, ErrorCode::InvalidData);
    }
}
