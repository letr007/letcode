use super::types::{
    ModelMetadata, ReasoningDefault, SNAPSHOT_SCHEMA_VERSION, Snapshot, SnapshotModel, Source,
};
use anyhow::{Result, bail};
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

pub(super) const V2_PROVIDERS: &[&str] = &[
    "alibaba",
    "anthropic",
    "cohere",
    "deepseek",
    "google",
    "inception",
    "liquid",
    "meragpt",
    "meta",
    "minimax",
    "mistral",
    "moonshotai",
    "morph",
    "nvidia",
    "openai",
    "perplexity",
    "poolside",
    "reflection",
    "sakana",
    "sarvam",
    "stepfun",
    "thinkingmachines",
    "unbiased",
    "upstage",
    "vispark",
    "vivgrid",
    "xai",
    "xiaomi",
    "zhipuai",
    "volcengine",
];
pub(super) const MODELS_URL: &str = "https://models.dev/models.json";
pub(super) const API_URL: &str = "https://models.dev/api.json";
pub(super) const V2_PROVIDER_URL: &str = "https://models.dev/experimental/v2.0/providers/{id}.json";

const OFFICIAL_PROVIDERS: &[(&str, &str)] = &[
    ("alibaba", "alibaba"),
    ("anthropic", "anthropic"),
    ("bytedance-seed", "volcengine"),
    ("cohere", "cohere"),
    ("deepseek", "deepseek"),
    ("google", "google"),
    ("inception", "inception"),
    ("liquid", "liquid"),
    ("meragpt", "meragpt"),
    ("meta", "meta"),
    ("minimax", "minimax"),
    ("mistral", "mistral"),
    ("moonshotai", "moonshotai"),
    ("morph", "morph"),
    ("nvidia", "nvidia"),
    ("openai", "openai"),
    ("perplexity", "perplexity"),
    ("poolside", "poolside"),
    ("reflection", "reflection"),
    ("sakana", "sakana"),
    ("sarvam", "sarvam"),
    ("stepfun", "stepfun"),
    ("thinkingmachines", "thinkingmachines"),
    ("unbiased", "unbiased"),
    ("upstage", "upstage"),
    ("vispark", "vispark"),
    ("vivgrid", "vivgrid"),
    ("xai", "xai"),
    ("xiaomi", "xiaomi"),
    ("zhipuai", "zhipuai"),
];

#[derive(Debug, Default)]
struct MetaSeed {
    name: Option<String>,
    context: Option<u64>,
    input: Option<u64>,
    output: Option<u64>,
    tools: Option<bool>,
    reasoning: Option<bool>,
    input_images: Option<bool>,
    input_pdf: Option<bool>,
    temperature: Option<bool>,
    top_p: Option<bool>,
    structured_output: Option<bool>,
    reasoning_efforts: Vec<String>,
    reasoning_default: Option<ReasoningDefault>,
    service_tiers: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
struct RawProviderV1 {
    #[serde(default)]
    models: BTreeMap<String, RawModelV1>,
}

#[derive(Debug, Default, Deserialize)]
struct RawModelV1 {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    tool_call: Option<bool>,
    #[serde(default)]
    reasoning: Option<bool>,
    #[serde(default)]
    temperature: Option<bool>,
    #[serde(default)]
    structured_output: Option<bool>,
    #[serde(default)]
    modalities: Option<RawModalities>,
    #[serde(default)]
    limit: Option<RawLimit>,
    #[serde(default)]
    reasoning_options: Option<Vec<RawReasoningOption>>,
    #[serde(default)]
    canonical_model_id: Option<String>,
    #[serde(default)]
    experimental: Option<Value>,
}

#[derive(Debug, Default, Deserialize)]
struct RawModalities {
    #[serde(default)]
    input: Vec<String>,
    #[serde(default)]
    output: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
struct RawLimit {
    #[serde(default)]
    context: Option<u64>,
    #[serde(default)]
    input: Option<u64>,
    #[serde(default)]
    output: Option<u64>,
}

#[derive(Debug, Default, Deserialize)]
struct RawReasoningOption {
    #[serde(default, rename = "type")]
    kind: String,
    #[serde(default)]
    values: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
struct RawProviderV2 {
    #[serde(default)]
    models: BTreeMap<String, RawModelV2>,
}

#[derive(Debug, Default, Deserialize)]
struct RawModelV2 {
    #[serde(default)]
    name: Option<String>,
    #[serde(default, rename = "type")]
    model_type: Option<String>,
    #[serde(default)]
    canonical_id: Option<String>,
    #[serde(default)]
    modalities: Option<RawModalities>,
    #[serde(default)]
    limit: Option<RawLimit>,
    #[serde(default)]
    capabilities: Option<RawCapabilitiesV2>,
}

#[derive(Debug, Default, Deserialize)]
struct RawCapabilitiesV2 {
    #[serde(default)]
    tools: Option<RawToolsV2>,
    #[serde(default)]
    reasoning: Option<RawReasoningV2>,
    #[serde(default)]
    structured_output: Option<bool>,
    #[serde(default)]
    temperature: Option<bool>,
    #[serde(default)]
    top_p: Option<bool>,
    #[serde(default)]
    service_tier: Option<Vec<String>>,
}

#[derive(Debug, Default, Deserialize)]
struct RawToolsV2 {
    #[serde(default)]
    supported: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
struct RawReasoningV2 {
    #[serde(default)]
    supported: Option<bool>,
    #[serde(default)]
    default: Option<RawReasoningDefaultV2>,
    #[serde(default)]
    effort: Option<Vec<String>>,
}

#[derive(Debug, Default, Deserialize)]
struct RawReasoningDefaultV2 {
    #[serde(default, rename = "type")]
    kind: String,
    #[serde(default)]
    value: Value,
}

pub(super) fn normalize(
    models_v1_json: &str,
    api_v1_json: &str,
    v2_json: &BTreeMap<String, String>,
    retrieved_at: String,
) -> Result<Snapshot> {
    let models_v1: BTreeMap<String, RawModelV1> = serde_json::from_str(models_v1_json)?;
    let api_v1: BTreeMap<String, RawProviderV1> = serde_json::from_str(api_v1_json)?;
    let mut v2 = BTreeMap::new();
    for (provider, json) in v2_json {
        v2.insert(
            provider.clone(),
            serde_json::from_str::<RawProviderV2>(json)?,
        );
    }

    let mut by_id: BTreeMap<String, SnapshotModel> = BTreeMap::new();
    for (key, raw) in &models_v1 {
        let Some((lab, _)) = key.split_once('/') else {
            continue;
        };
        if official_provider(lab).is_none() || !outputs_text(raw.modalities.as_ref()) {
            continue;
        }
        let mut aliases = vec![key.clone()];
        add_alias_variants(&mut aliases, key);
        by_id.insert(
            key.clone(),
            SnapshotModel {
                lab: lab.to_string(),
                aliases,
                metadata: metadata_from_seed(key, raw.name.as_deref(), seed_from_v1(raw)),
            },
        );
    }

    for (lab, provider) in OFFICIAL_PROVIDERS {
        let Some(provider_models) = api_v1.get(*provider) else {
            continue;
        };
        for (wire, raw) in &provider_models.models {
            if !is_official_api_entry(lab, wire, raw, &models_v1) {
                continue;
            }
            let direct_id = format!("{lab}/{wire}");
            let canonical = raw
                .canonical_model_id
                .clone()
                .filter(|id| is_official_canonical(lab, id));
            let target_id = canonical
                .clone()
                .filter(|id| by_id.contains_key(id))
                .or_else(|| by_id.contains_key(&direct_id).then_some(direct_id.clone()))
                .or_else(|| {
                    if !outputs_text(raw.modalities.as_ref()) {
                        return None;
                    }
                    let id = canonical.unwrap_or(direct_id);
                    let seed = seed_from_v1(raw);
                    by_id.insert(
                        id.clone(),
                        SnapshotModel {
                            lab: lab.to_string(),
                            aliases: Vec::new(),
                            metadata: metadata_from_seed(&id, raw.name.as_deref(), seed),
                        },
                    );
                    Some(id)
                });
            let Some(target_id) = target_id else {
                continue;
            };
            if let Some(model) = by_id.get_mut(&target_id) {
                merge_missing(&mut model.metadata, seed_from_v1(raw));
                add_alias_variants(&mut model.aliases, wire);
                add_alias_variants(&mut model.aliases, &format!("{provider}/{wire}"));
            }
        }
    }

    for (provider, provider_models) in &v2 {
        let Some(lab) = OFFICIAL_PROVIDERS
            .iter()
            .find_map(|(lab, official)| (*official == provider).then_some(*lab))
        else {
            continue;
        };
        for (wire, raw) in &provider_models.models {
            if raw
                .canonical_id
                .as_deref()
                .is_some_and(|id| !is_official_canonical(lab, id))
            {
                continue;
            }
            if matches!(raw.model_type.as_deref(), Some(kind) if kind != "chat") {
                continue;
            }
            let direct_id = format!("{lab}/{wire}");
            let canonical = raw
                .canonical_id
                .clone()
                .filter(|id| is_official_canonical(lab, id));
            let target_id = canonical
                .clone()
                .filter(|id| by_id.contains_key(id))
                .or_else(|| by_id.contains_key(&direct_id).then_some(direct_id.clone()))
                .or_else(|| {
                    if !outputs_text(raw.modalities.as_ref()) {
                        return None;
                    }
                    let id = canonical.unwrap_or(direct_id);
                    let seed = seed_from_v2(raw);
                    by_id.insert(
                        id.clone(),
                        SnapshotModel {
                            lab: lab.to_string(),
                            aliases: Vec::new(),
                            metadata: metadata_from_seed(&id, raw.name.as_deref(), seed),
                        },
                    );
                    Some(id)
                });
            let Some(target_id) = target_id else {
                continue;
            };
            if let Some(model) = by_id.get_mut(&target_id) {
                merge_override(&mut model.metadata, seed_from_v2(raw));
                add_alias_variants(&mut model.aliases, wire);
                add_alias_variants(&mut model.aliases, &format!("{provider}/{wire}"));
            }
        }
    }

    let mut models: Vec<SnapshotModel> = by_id.into_values().collect();
    if models.is_empty() {
        bail!("models.dev snapshot contains no official text models");
    }
    for model in &mut models {
        if model.metadata.id.is_empty() || model.metadata.name.is_empty() {
            bail!("models.dev snapshot contains a model without id or name");
        }
        add_alias_variants(&mut model.aliases, &model.metadata.id);
        model.aliases.sort();
        model.aliases.dedup();
    }
    models.sort_by(|left, right| left.metadata.id.cmp(&right.metadata.id));

    Ok(Snapshot {
        schema_version: SNAPSHOT_SCHEMA_VERSION,
        source: Source {
            name: "models.dev".to_string(),
            license: "MIT".to_string(),
            retrieved_at,
            models_url: MODELS_URL.to_string(),
            api_url: API_URL.to_string(),
            v2_providers: V2_PROVIDERS.iter().map(|id| (*id).to_string()).collect(),
        },
        models,
    })
}

fn official_provider(lab: &str) -> Option<&'static str> {
    OFFICIAL_PROVIDERS
        .iter()
        .find_map(|(official, provider)| (*official == lab).then_some(*provider))
}

fn is_official_canonical(lab: &str, canonical: &str) -> bool {
    canonical
        .split_once('/')
        .is_some_and(|(owner, rest)| owner == lab && !rest.is_empty() && !rest.contains('/'))
}

fn is_official_api_entry(
    lab: &str,
    wire: &str,
    raw: &RawModelV1,
    models_v1: &BTreeMap<String, RawModelV1>,
) -> bool {
    match raw.canonical_model_id.as_deref() {
        Some(canonical) => is_official_canonical(lab, canonical),
        None => models_v1.contains_key(&format!("{lab}/{wire}")),
    }
}

fn outputs_text(modalities: Option<&RawModalities>) -> bool {
    modalities.is_none_or(|value| value.output.iter().any(|kind| kind == "text"))
}

fn seed_from_v1(raw: &RawModelV1) -> MetaSeed {
    MetaSeed {
        name: raw.name.clone(),
        context: raw.limit.as_ref().and_then(|limit| limit.context),
        input: raw.limit.as_ref().and_then(|limit| limit.input),
        output: raw.limit.as_ref().and_then(|limit| limit.output),
        tools: raw.tool_call,
        reasoning: raw.reasoning,
        input_images: raw
            .modalities
            .as_ref()
            .map(|modalities| modalities.input.iter().any(|kind| is_image(kind))),
        input_pdf: raw
            .modalities
            .as_ref()
            .map(|modalities| modalities.input.iter().any(|kind| is_pdf(kind))),
        temperature: raw.temperature,
        top_p: None,
        structured_output: raw.structured_output,
        reasoning_efforts: reasoning_efforts(raw.reasoning_options.as_deref()),
        reasoning_default: None,
        service_tiers: service_tiers_from_experimental(raw.experimental.as_ref()),
    }
}

fn seed_from_v2(raw: &RawModelV2) -> MetaSeed {
    let capabilities = raw.capabilities.as_ref();
    let reasoning = capabilities.and_then(|value| value.reasoning.as_ref());
    MetaSeed {
        name: raw.name.clone(),
        context: raw.limit.as_ref().and_then(|limit| limit.context),
        input: raw.limit.as_ref().and_then(|limit| limit.input),
        output: raw.limit.as_ref().and_then(|limit| limit.output),
        tools: capabilities
            .and_then(|value| value.tools.as_ref())
            .and_then(|tools| tools.supported),
        reasoning: reasoning.and_then(|value| value.supported),
        input_images: raw
            .modalities
            .as_ref()
            .map(|modalities| modalities.input.iter().any(|kind| is_image(kind))),
        input_pdf: raw
            .modalities
            .as_ref()
            .map(|modalities| modalities.input.iter().any(|kind| is_pdf(kind))),
        temperature: capabilities.and_then(|value| value.temperature),
        top_p: capabilities.and_then(|value| value.top_p),
        structured_output: capabilities.and_then(|value| value.structured_output),
        reasoning_efforts: reasoning
            .and_then(|value| value.effort.clone())
            .unwrap_or_default(),
        reasoning_default: reasoning
            .and_then(|value| value.default.as_ref())
            .map(|value| ReasoningDefault {
                kind: value.kind.clone(),
                value: value.value.clone(),
            }),
        service_tiers: capabilities
            .and_then(|value| value.service_tier.clone())
            .unwrap_or_default(),
    }
}

fn metadata_from_seed(id: &str, fallback_name: Option<&str>, seed: MetaSeed) -> ModelMetadata {
    ModelMetadata {
        id: id.to_string(),
        name: seed
            .name
            .or_else(|| fallback_name.map(str::to_string))
            .unwrap_or_else(|| id.to_string()),
        context: seed.context,
        input: seed.input,
        output: seed.output,
        tools: seed.tools,
        reasoning: seed.reasoning,
        input_images: seed.input_images,
        input_pdf: seed.input_pdf,
        temperature: seed.temperature,
        top_p: seed.top_p,
        structured_output: seed.structured_output,
        reasoning_efforts: seed.reasoning_efforts,
        reasoning_default: seed.reasoning_default,
        service_tiers: seed.service_tiers,
    }
}

fn merge_missing(metadata: &mut ModelMetadata, seed: MetaSeed) {
    macro_rules! merge {
        ($field:ident) => {
            if metadata.$field.is_none() {
                metadata.$field = seed.$field;
            }
        };
    }
    merge!(context);
    merge!(input);
    merge!(output);
    merge!(tools);
    merge!(reasoning);
    merge!(input_images);
    merge!(input_pdf);
    merge!(temperature);
    merge!(top_p);
    merge!(structured_output);
    if metadata.reasoning_efforts.is_empty() {
        metadata.reasoning_efforts = seed.reasoning_efforts;
    }
    if metadata.reasoning_default.is_none() {
        metadata.reasoning_default = seed.reasoning_default;
    }
    if metadata.service_tiers.is_empty() {
        metadata.service_tiers = seed.service_tiers;
    }
}

fn merge_override(metadata: &mut ModelMetadata, seed: MetaSeed) {
    if let Some(name) = seed.name {
        metadata.name = name;
    }
    macro_rules! replace {
        ($field:ident) => {
            if seed.$field.is_some() {
                metadata.$field = seed.$field;
            }
        };
    }
    replace!(context);
    replace!(input);
    replace!(output);
    replace!(tools);
    replace!(reasoning);
    replace!(input_images);
    replace!(input_pdf);
    replace!(temperature);
    replace!(top_p);
    replace!(structured_output);
    if !seed.reasoning_efforts.is_empty() {
        metadata.reasoning_efforts = seed.reasoning_efforts;
    }
    if seed.reasoning_default.is_some() {
        metadata.reasoning_default = seed.reasoning_default;
    }
    if !seed.service_tiers.is_empty() {
        metadata.service_tiers = seed.service_tiers;
    }
    if metadata.reasoning == Some(false) {
        metadata.reasoning_default = None;
        metadata.reasoning_efforts.clear();
    }
}

fn reasoning_efforts(options: Option<&[RawReasoningOption]>) -> Vec<String> {
    options
        .into_iter()
        .flatten()
        .filter(|option| option.kind == "effort")
        .flat_map(|option| option.values.iter().cloned())
        .collect()
}

fn service_tiers_from_experimental(experimental: Option<&Value>) -> Vec<String> {
    let Some(modes) = experimental
        .and_then(|value| value.get("modes"))
        .and_then(Value::as_object)
    else {
        return Vec::new();
    };
    let tiers: BTreeSet<&str> = modes
        .values()
        .filter_map(|mode| {
            let body = mode
                .get("body")
                .or_else(|| mode.get("provider")?.get("body"))?;
            body.get("service_tier")
                .or_else(|| body.get("speed"))
                .and_then(Value::as_str)
        })
        .collect();
    tiers.into_iter().map(str::to_string).collect()
}

fn is_image(kind: &str) -> bool {
    kind == "image" || kind.starts_with("image/")
}

fn is_pdf(kind: &str) -> bool {
    kind == "pdf" || kind == "application/pdf"
}

fn add_alias_variants(aliases: &mut Vec<String>, value: &str) {
    if value.is_empty() {
        return;
    }
    aliases.push(value.to_string());
    if let Some((_, short)) = value.split_once('/')
        && !short.is_empty()
    {
        aliases.push(short.to_string());
    }
}
