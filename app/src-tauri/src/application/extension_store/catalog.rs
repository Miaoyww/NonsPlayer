use super::*;

pub(super) fn github_fallbacks(fields: &Map<String, Value>, kind: Kind) -> Vec<String> {
    let Some(repository) = fields.get("repository").and_then(Value::as_str) else {
        return Vec::new();
    };
    let Ok(mut url) = Url::parse(repository) else {
        return Vec::new();
    };
    if url.scheme() != "https" || url.host_str() != Some("github.com") {
        return Vec::new();
    }
    let Some(mut repository_segments) = url.path_segments().map(|s| s.collect::<Vec<_>>()) else {
        return Vec::new();
    };
    if repository_segments
        .last()
        .is_some_and(|segment| segment.is_empty())
    {
        repository_segments.pop();
    }
    if repository_segments.len() != 2
        || repository_segments
            .iter()
            .any(|segment| segment.is_empty() || matches!(*segment, "." | ".."))
    {
        return Vec::new();
    }
    let Some(tag) = fields
        .get("release")
        .and_then(|value| value.get("tag"))
        .and_then(Value::as_str)
    else {
        return Vec::new();
    };
    let Some(id) = fields.get("id").and_then(Value::as_str) else {
        return Vec::new();
    };
    let Some(version) = fields.get("version").and_then(Value::as_str) else {
        return Vec::new();
    };
    url.set_query(None);
    url.set_fragment(None);
    let mut names = vec![format!("{id}-{version}.zip"), format!("{id}-{tag}.zip")];
    if kind == Kind::Adapter {
        names.swap(0, 1);
    }
    names.dedup();
    names
        .into_iter()
        .filter_map(|name| {
            let mut candidate = url.clone();
            let mut segments = candidate.path_segments_mut().ok()?;
            segments.pop_if_empty();
            segments.push("releases");
            segments.push("download");
            segments.push(tag);
            segments.push(&name);
            drop(segments);
            Some(candidate.to_string())
        })
        .collect()
}

pub(super) fn text<'a>(
    fields: &'a Map<String, Value>,
    key: &str,
    limit: usize,
) -> AppResult<&'a str> {
    fields
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty() && s.len() <= limit && !s.chars().any(char::is_control))
        .ok_or_else(|| format!("商店字段无效：{key}"))
}
pub(super) fn validate_repository(fields: &Map<String, Value>) -> AppResult<String> {
    let repository =
        text(fields, "repository", 2048).map_err(|_| "商店条目必须声明公开的 HTTP(S) 代码仓库")?;
    let url = Url::parse(repository).map_err(|_| "商店代码仓库地址无效")?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || !url
            .path_segments()
            .is_some_and(|mut segments| segments.any(|segment| !segment.is_empty()))
    {
        return Err("商店代码仓库地址无效".into());
    }
    Ok(repository.to_owned())
}
pub(super) fn validate_store_authors(fields: &Map<String, Value>) -> AppResult<Vec<AdapterAuthor>> {
    let authors: Vec<AdapterAuthor> = serde_json::from_value(
        fields
            .get("authors")
            .cloned()
            .ok_or("商店条目必须声明作者")?,
    )
    .map_err(|_| "商店条目作者信息无效")?;
    if authors.is_empty() {
        return Err("商店条目必须声明作者".into());
    }
    crate::music::adapter_install::validate_authors(&authors)
        .map_err(|_| "商店条目作者信息无效")?;
    Ok(authors)
}
pub(super) fn strings(value: &Value) -> AppResult<()> {
    let values = value.as_array().ok_or("商店字段必须是文本列表")?;
    if values.len() > 128
        || values.iter().any(|v| {
            v.as_str()
                .is_none_or(|s| s.is_empty() || s.len() > 2048 || s.chars().any(char::is_control))
        })
    {
        return Err("商店文本列表无效".into());
    }
    Ok(())
}
pub(super) fn parse_catalog(bytes: &[u8]) -> AppResult<Catalog> {
    if bytes.len() > INDEX_BYTES {
        return Err("商店索引超过大小上限".into());
    }
    let value: Value = serde_json::from_slice(bytes).map_err(|error| {
        crate::infrastructure::diagnostics::warn("extension_store.index_json", error);
        "商店索引格式无效".to_owned()
    })?;
    let root = value.as_object().ok_or("商店索引无效")?;
    if root.get("schema_version").and_then(Value::as_u64) != Some(1) {
        return Err("不支持此商店索引版本".into());
    }
    let generated_at = text(root, "generated_at", 128)?.to_owned();
    let mut entries = Vec::new();
    let mut identities = HashSet::new();
    for (field, kind) in [("plugins", Kind::Plugin), ("adapters", Kind::Adapter)] {
        let values = root
            .get(field)
            .and_then(Value::as_array)
            .ok_or("商店条目列表无效")?;
        if entries.len() + values.len() > MAX_ENTRIES {
            return Err("商店条目数量超过上限".into());
        }
        for value in values {
            let fields = value.as_object().ok_or("商店条目无效")?.clone();
            let id = text(&fields, "id", 128)?;
            if !crate::plugins::manifest::valid_id(id)
                || !identities.insert((kind.as_str(), id.to_owned()))
                || text(&fields, "kind", 16)? != kind.as_str()
            {
                return Err("商店条目标识无效或重复".into());
            }
            text(&fields, "name", 512)?;
            Version::parse(text(&fields, "version", 128)?).map_err(|_| "商店版本号无效")?;
            let repository = validate_repository(&fields)?;
            let authors = validate_store_authors(&fields)?;
            for flag in ["blocked", "deprecated", "unavailable"] {
                if fields.get(flag).and_then(Value::as_bool).is_none() {
                    return Err(format!("商店状态无效：{flag}"));
                }
            }
            if fields.get("installable").is_some_and(|v| !v.is_boolean()) {
                return Err("商店安装状态无效".into());
            }
            for key in ["platforms", "searchPlatforms", "fileRoots", "labels"] {
                if let Some(value) = fields.get(key) {
                    strings(value)?;
                }
            }
            if kind == Kind::Plugin {
                let engines = fields
                    .get("engines")
                    .and_then(Value::as_object)
                    .ok_or("插件缺少版本兼容声明")?;
                for key in ["app", "pluginApi", "uiApi"] {
                    VersionReq::parse(text(engines, key, 256)?)
                        .map_err(|_| "插件版本兼容范围无效")?;
                }
                strings(fields.get("permissions").ok_or("插件缺少权限声明")?)?;
            } else {
                match fields.get("distribution").and_then(Value::as_str) {
                    Some("source") => (),
                    Some("component") => {
                        if fields
                            .get("contractVersion")
                            .and_then(Value::as_u64)
                            .is_none()
                        {
                            return Err("适配器缺少契约版本".into());
                        }
                        let permissions = fields
                            .get("permissions")
                            .and_then(Value::as_object)
                            .ok_or("适配器权限声明无效")?;
                        for key in ["system", "state", "credentials"] {
                            if permissions.get(key).and_then(Value::as_bool).is_none() {
                                return Err("适配器权限字段无效".into());
                            }
                        }
                    }
                    _ => return Err("不支持此适配器分发类型".into()),
                }
            }
            let artifact = fields
                .get("artifact")
                .filter(|v| !v.is_null())
                .map(|v| {
                    serde_json::from_value::<Artifact>(v.clone())
                        .map_err(|_| "安装包声明无效".to_owned())
                })
                .transpose();
            let (mut artifact, artifact_error) = match artifact {
                Ok(artifact) => (artifact, None),
                Err(_) => (None, Some("安装包声明无效，暂不可安装")),
            };
            if artifact.as_ref().is_some_and(|artifact| {
                Url::parse(&artifact.url)
                    .ok()
                    .is_none_or(|url| url.host_str() != Some("github.com"))
            }) {
                if let Some(artifact) = &mut artifact {
                    artifact.fallbacks = github_fallbacks(&fields, kind);
                }
            }
            entries.push(Entry {
                kind,
                fields,
                repository,
                authors,
                artifact,
                artifact_error,
            });
        }
    }
    Ok(Catalog {
        generated_at,
        entries,
    })
}

pub(super) fn higher_version(version: &str, installed: Option<&str>) -> AppResult<()> {
    let new = Version::parse(version).map_err(|_| "待安装版本号无效")?;
    if let Some(installed) = installed {
        let old = Version::parse(installed).map_err(|_| "已安装版本无效")?;
        if new.cmp_precedence(&old) != std::cmp::Ordering::Greater {
            return Err("只能安装更高版本".into());
        }
    }
    Ok(())
}

// Redirects are manual: every hop is checked for a valid HTTP(S) URL.
pub(super) fn secure_url(raw: &str) -> AppResult<Url> {
    let url = Url::parse(raw).map_err(|_| "商店链接无效")?;
    if raw.len() > 8192
        || !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || raw.contains(['\\', '\r', '\n'])
    {
        return Err("商店链接不符合安全要求".into());
    }
    Ok(url)
}
pub(super) fn release_url(raw: &str, _redirected: bool) -> AppResult<Url> {
    secure_url(raw)
}

pub(super) fn native_version(lock: &str) -> AppResult<&str> {
    lock.split("[[package]]")
        .find_map(|package| {
            let mut lines = package
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty());
            if lines.next()? != "name = \"nons-adapter-netease\"" {
                return None;
            }
            let version = lines
                .next()?
                .strip_prefix("version = \"")?
                .strip_suffix('"')?;
            Version::parse(version).ok()?;
            Some(version)
        })
        .ok_or_else(|| "随包原生适配器版本缺失".into())
}
pub(super) fn select_source(store: &Store, source: Option<Source>) -> AppResult<Source> {
    if let Some(source) = source {
        // Persist intent before the first await, including failed network attempts.
        store.set_setting(SOURCE_KEY, source.setting())?;
        Ok(source)
    } else {
        match store.setting(SOURCE_KEY)?.as_deref() {
            Some("github") => Ok(Source::Github),
            Some("cdn") | None => Ok(Source::Cdn),
            _ => Err("已保存的商店来源无效".into()),
        }
    }
}
pub(super) fn find_entry<'a>(catalog: &'a Catalog, kind: Kind, id: &str) -> AppResult<&'a Entry> {
    catalog
        .entries
        .iter()
        .find(|entry| entry.kind == kind && entry.text("id") == id)
        .ok_or_else(|| "此扩展已从商店移除".into())
}
pub(super) fn unchanged_artifact(current: &Artifact, reviewed: &Artifact) -> AppResult<()> {
    if current != reviewed {
        return Err("商店安装包已变化，请重新准备并确认".into());
    }
    Ok(())
}

pub(super) fn normalized_repository(value: &str) -> Option<String> {
    let url = Url::parse(value).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let host = url.host_str()?.to_ascii_lowercase();
    let authority = url
        .port()
        .map(|port| format!("{host}:{port}"))
        .unwrap_or(host);
    let mut path = url.path().trim_end_matches('/').to_ascii_lowercase();
    if let Some(stripped) = path.strip_suffix(".git") {
        path = stripped.to_owned();
    }
    Some(format!("{}://{authority}{path}", url.scheme()))
}
pub(super) fn author_names(authors: &[AdapterAuthor]) -> Vec<String> {
    let mut names = authors
        .iter()
        .map(|author| author.name.trim().to_owned())
        .collect::<Vec<_>>();
    names.sort();
    names
}
