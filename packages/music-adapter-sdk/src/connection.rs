use super::account::{AccountRecord, OpaqueCredential};
use super::{ErrorCode, MusicResult};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "operation", rename_all = "camelCase", deny_unknown_fields)]
pub enum ConnectionRequest {
    Begin {
        #[serde(default)]
        method: Option<String>,
    },
    Submit {
        key: String,
        values: BTreeMap<String, String>,
    },
    Poll {
        key: String,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(
    tag = "type",
    content = "data",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ConnectionPresentation {
    Challenge {
        key: String,
        image: String,
    },
    Form {
        key: String,
        title: String,
        description: String,
        submit_label: String,
        fields: Vec<ConnectionFormField>,
    },
    Progress {
        code: i64,
        message: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConnectionFormField {
    pub id: String,
    pub label: String,
    pub kind: ConnectionFormFieldKind,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub placeholder: String,
    #[serde(default)]
    pub options: Vec<ConnectionFormOption>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub enum ConnectionFormFieldKind {
    Text,
    Password,
    Url,
    Select,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(deny_unknown_fields)]
pub struct ConnectionFormOption {
    pub label: String,
    pub value: String,
}

pub struct ConnectionOutcome {
    pub presentation: ConnectionPresentation,
    pub credential: Option<(AccountRecord, OpaqueCredential)>,
}

impl ConnectionPresentation {
    pub fn validate(&self) -> MusicResult<()> {
        match self {
            Self::Challenge { key, image }
                if key.is_empty() || key.len() > 256 || image.len() > 64 * 1024 =>
            {
                Err(ErrorCode::InvalidData.into())
            }
            Self::Progress { message, .. } if message.len() > 1024 => {
                Err(ErrorCode::InvalidData.into())
            }
            Self::Form {
                key,
                title,
                description,
                submit_label,
                fields,
            } => self.validate_form(key, title, description, submit_label, fields),
            _ => Ok(()),
        }
    }
    fn validate_form(
        &self,
        key: &str,
        title: &str,
        description: &str,
        submit_label: &str,
        fields: &[ConnectionFormField],
    ) -> MusicResult<()> {
        if key.is_empty()
            || key.len() > 256
            || title.trim().is_empty()
            || title.len() > 128
            || description.len() > 1024
            || submit_label.trim().is_empty()
            || submit_label.len() > 64
            || fields.is_empty()
            || fields.len() > 16
        {
            return Err(ErrorCode::InvalidData.into());
        }
        let mut ids = BTreeSet::new();
        for field in fields {
            if field.id.is_empty()
                || field.id.len() > 64
                || !field
                    .id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
                || !ids.insert(&field.id)
                || field.label.trim().is_empty()
                || field.label.len() > 128
                || field.placeholder.len() > 256
                || (field.kind == ConnectionFormFieldKind::Select
                    && (field.options.is_empty()
                        || field.options.len() > 32
                        || field.options.iter().any(|option| {
                            option.label.trim().is_empty() || option.value.len() > 256
                        })))
                || (field.kind != ConnectionFormFieldKind::Select && !field.options.is_empty())
            {
                return Err(ErrorCode::InvalidData.into());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_generated_connection_forms() {
        let presentation = ConnectionPresentation::Form {
            key: "server".into(),
            title: "连接服务器".into(),
            description: "填写地址和账号".into(),
            submit_label: "连接".into(),
            fields: vec![
                ConnectionFormField {
                    id: "url".into(),
                    label: "服务器地址".into(),
                    kind: ConnectionFormFieldKind::Url,
                    required: true,
                    placeholder: "http://nas:4533".into(),
                    options: vec![],
                },
                ConnectionFormField {
                    id: "password".into(),
                    label: "密码".into(),
                    kind: ConnectionFormFieldKind::Password,
                    required: true,
                    placeholder: String::new(),
                    options: vec![],
                },
            ],
        };
        presentation.validate().unwrap();
    }
}
