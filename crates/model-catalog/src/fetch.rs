//! Parsing one catalogue document.
//!
//! The upstream shape is a map of provider id to its models, and each model's
//! metadata is optional and loosely typed. Every field is read defensively: a
//! value of the wrong type is dropped rather than failing the whole document,
//! because a catalogue is advisory and one malformed entry must not cost the
//! user every other suggestion.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;

use serde::de::{self, Deserialize, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};

use crate::suggest::{
    Catalog, CatalogModalities, CatalogModel, CatalogProvider, CatalogReasoningOption,
};

/// Why a catalogue could not be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CatalogFetchError {
    #[error("the catalogue could not be reached")]
    Unreachable,
    #[error("the catalogue was not valid JSON")]
    InvalidJson,
    #[error("the catalogue had an unexpected shape")]
    InvalidShape,
}

/// The endpoint the catalogue is read from.
pub const CATALOG_URL: &str = "https://models.dev/api.json";

pub fn catalog_url() -> &'static str {
    CATALOG_URL
}

/// Parses one catalogue document into the shape the editor queries.
///
/// The document is a map of provider id to a provider object with a `models`
/// map. Anything else is an invalid shape; a single unusable model inside a
/// valid provider is skipped.
///
/// Streams directly from JSON tokens into [`Catalog`] without constructing an
/// intermediate `serde_json::Value` DOM.
pub fn parse_catalog(body: &str) -> Result<Catalog, CatalogFetchError> {
    match serde_json::from_str::<ParsedRoot>(body) {
        Ok(ParsedRoot::Catalog(catalog)) => Ok(catalog),
        Ok(ParsedRoot::InvalidShape) => Err(CatalogFetchError::InvalidShape),
        Err(err) => match err.classify() {
            serde_json::error::Category::Data => Err(CatalogFetchError::InvalidShape),
            serde_json::error::Category::Syntax
            | serde_json::error::Category::Eof
            | serde_json::error::Category::Io => Err(CatalogFetchError::InvalidJson),
        },
    }
}

/// Borrows unescaped JSON object keys directly from the input slice so field
/// dispatch allocates zero heap strings on the common path.
struct StrKey<'de>(Cow<'de, str>);

impl<'de> Deserialize<'de> for StrKey<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct KeyVisitor;

        impl<'de> Visitor<'de> for KeyVisitor {
            type Value = StrKey<'de>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a JSON object key")
            }

            fn visit_borrowed_str<E: de::Error>(self, value: &'de str) -> Result<Self::Value, E> {
                Ok(StrKey(Cow::Borrowed(value)))
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
                Ok(StrKey(Cow::Owned(value.to_string())))
            }

            fn visit_string<E: de::Error>(self, value: String) -> Result<Self::Value, E> {
                Ok(StrKey(Cow::Owned(value)))
            }
        }

        deserializer.deserialize_str(KeyVisitor)
    }
}

fn drain_seq<'de, A: SeqAccess<'de>>(mut seq: A) -> Result<(), A::Error> {
    while seq.next_element::<IgnoredAny>()?.is_some() {}
    Ok(())
}

fn drain_map<'de, A: MapAccess<'de>>(mut map: A) -> Result<(), A::Error> {
    while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
    Ok(())
}

/// Generates fallback `Visitor` methods that ignore unexpected JSON value kinds
/// while draining nested arrays/objects so syntax errors inside mistyped fields
/// still surface as [`CatalogFetchError::InvalidJson`].
macro_rules! ignore_unexpected_json_kinds {
    ($default_expr:expr; $($kind:ident),* $(,)?) => {
        $(
            ignore_unexpected_json_kinds!(@one $default_expr; $kind);
        )*
    };
    (@one $default_expr:expr; bool) => {
        fn visit_bool<E: de::Error>(self, _: bool) -> Result<Self::Value, E> {
            Ok($default_expr)
        }
    };
    (@one $default_expr:expr; ints) => {
        fn visit_i64<E: de::Error>(self, _: i64) -> Result<Self::Value, E> {
            Ok($default_expr)
        }
        fn visit_u64<E: de::Error>(self, _: u64) -> Result<Self::Value, E> {
            Ok($default_expr)
        }
        fn visit_i128<E: de::Error>(self, _: i128) -> Result<Self::Value, E> {
            Ok($default_expr)
        }
        fn visit_u128<E: de::Error>(self, _: u128) -> Result<Self::Value, E> {
            Ok($default_expr)
        }
    };
    (@one $default_expr:expr; float) => {
        fn visit_f64<E: de::Error>(self, _: f64) -> Result<Self::Value, E> {
            Ok($default_expr)
        }
    };
    (@one $default_expr:expr; str) => {
        fn visit_str<E: de::Error>(self, _: &str) -> Result<Self::Value, E> {
            Ok($default_expr)
        }
        fn visit_string<E: de::Error>(self, _: String) -> Result<Self::Value, E> {
            Ok($default_expr)
        }
    };
    (@one $default_expr:expr; null) => {
        fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok($default_expr)
        }
        fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok($default_expr)
        }
    };
    (@one $default_expr:expr; seq) => {
        fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
            drain_seq(seq)?;
            Ok($default_expr)
        }
    };
    (@one $default_expr:expr; map) => {
        fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
            drain_map(map)?;
            Ok($default_expr)
        }
    };
}

enum ParsedRoot {
    Catalog(Catalog),
    InvalidShape,
}

impl<'de> Deserialize<'de> for ParsedRoot {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct RootVisitor;

        impl<'de> Visitor<'de> for RootVisitor {
            type Value = ParsedRoot;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a catalogue JSON object")
            }

            ignore_unexpected_json_kinds!(ParsedRoot::InvalidShape; bool, ints, float, str, null, seq);

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut catalog = Catalog::default();
                while let Some(provider_id) = map.next_key::<String>()? {
                    let parsed = map.next_value::<LenientProvider>()?;
                    if let Some(provider) = parsed.into_catalog_provider(&provider_id) {
                        catalog.providers.insert(provider_id, provider);
                    } else {
                        catalog.providers.remove(&provider_id);
                    }
                }
                Ok(ParsedRoot::Catalog(catalog))
            }
        }

        deserializer.deserialize_any(RootVisitor)
    }
}

/// Reads an optional string field, dropping a value of any other type.
struct LenientString(Option<String>);

impl<'de> Deserialize<'de> for LenientString {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct StringVisitor;

        impl<'de> Visitor<'de> for StringVisitor {
            type Value = LenientString;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("any JSON value")
            }

            ignore_unexpected_json_kinds!(LenientString(None); bool, ints, float, null, seq, map);

            fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
                Ok(LenientString(Some(value.to_string())))
            }

            fn visit_string<E: de::Error>(self, value: String) -> Result<Self::Value, E> {
                Ok(LenientString(Some(value)))
            }
        }

        deserializer.deserialize_any(StringVisitor)
    }
}

/// Reads an optional boolean field, dropping a value of any other type.
struct LenientBool(Option<bool>);

impl<'de> Deserialize<'de> for LenientBool {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct BoolVisitor;

        impl<'de> Visitor<'de> for BoolVisitor {
            type Value = LenientBool;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("any JSON value")
            }

            ignore_unexpected_json_kinds!(LenientBool(None); ints, float, str, null, seq, map);

            fn visit_bool<E: de::Error>(self, value: bool) -> Result<Self::Value, E> {
                Ok(LenientBool(Some(value)))
            }
        }

        deserializer.deserialize_any(BoolVisitor)
    }
}

/// Reads an optional token count, dropping a non-integer or one that does not
/// fit the stored width.
struct LenientTokenCount(Option<u32>);

impl<'de> Deserialize<'de> for LenientTokenCount {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct TokenCountVisitor;

        impl<'de> Visitor<'de> for TokenCountVisitor {
            type Value = LenientTokenCount;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("any JSON value")
            }

            ignore_unexpected_json_kinds!(LenientTokenCount(None); bool, float, str, null, seq, map);

            fn visit_u64<E: de::Error>(self, value: u64) -> Result<Self::Value, E> {
                Ok(LenientTokenCount(u32::try_from(value).ok()))
            }

            fn visit_i64<E: de::Error>(self, value: i64) -> Result<Self::Value, E> {
                Ok(LenientTokenCount(u32::try_from(value).ok()))
            }

            fn visit_u128<E: de::Error>(self, value: u128) -> Result<Self::Value, E> {
                Ok(LenientTokenCount(u32::try_from(value).ok()))
            }

            fn visit_i128<E: de::Error>(self, value: i128) -> Result<Self::Value, E> {
                Ok(LenientTokenCount(u32::try_from(value).ok()))
            }
        }

        deserializer.deserialize_any(TokenCountVisitor)
    }
}

/// Reads a JSON array of strings, dropping non-string elements, or returns
/// `None` if the JSON value itself is not an array.
struct LenientStringArray(Option<Vec<String>>);

impl<'de> Deserialize<'de> for LenientStringArray {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct StringArrayVisitor;

        impl<'de> Visitor<'de> for StringArrayVisitor {
            type Value = LenientStringArray;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("any JSON value")
            }

            ignore_unexpected_json_kinds!(LenientStringArray(None); bool, ints, float, str, null, map);

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut out = Vec::new();
                while let Some(item) = seq.next_element::<LenientString>()? {
                    if let Some(s) = item.0 {
                        out.push(s);
                    }
                }
                Ok(LenientStringArray(Some(out)))
            }
        }

        deserializer.deserialize_any(StringArrayVisitor)
    }
}

#[derive(Default)]
struct LenientLimit {
    context: Option<u32>,
    input: Option<u32>,
    output: Option<u32>,
}

impl<'de> Deserialize<'de> for LenientLimit {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct LimitVisitor;

        impl<'de> Visitor<'de> for LimitVisitor {
            type Value = LenientLimit;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("any JSON value")
            }

            ignore_unexpected_json_kinds!(LenientLimit::default(); bool, ints, float, str, null, seq);

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut limit = LenientLimit::default();
                while let Some(StrKey(key)) = map.next_key::<StrKey<'de>>()? {
                    match key.as_ref() {
                        "context" => limit.context = map.next_value::<LenientTokenCount>()?.0,
                        "input" => limit.input = map.next_value::<LenientTokenCount>()?.0,
                        "output" => limit.output = map.next_value::<LenientTokenCount>()?.0,
                        _ => {
                            let _ = map.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Ok(limit)
            }
        }

        deserializer.deserialize_any(LimitVisitor)
    }
}

struct ParsedModalities {
    /// `Some(_)` iff `"input"` was a JSON array (even empty), preserving the
    /// distinction between an absent/mistyped input modality list and a present
    /// list that does not include `"image"` / `"pdf"`.
    input: Option<Vec<String>>,
    output: Vec<String>,
}

struct LenientModalities(Option<ParsedModalities>);

impl<'de> Deserialize<'de> for LenientModalities {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ModalitiesVisitor;

        impl<'de> Visitor<'de> for ModalitiesVisitor {
            type Value = LenientModalities;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("any JSON value")
            }

            ignore_unexpected_json_kinds!(LenientModalities(None); bool, ints, float, str, null, seq);

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut input = None;
                let mut output = Vec::new();
                while let Some(StrKey(key)) = map.next_key::<StrKey<'de>>()? {
                    match key.as_ref() {
                        "input" => input = map.next_value::<LenientStringArray>()?.0,
                        "output" => {
                            output = map
                                .next_value::<LenientStringArray>()?
                                .0
                                .unwrap_or_default();
                        }
                        _ => {
                            let _ = map.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Ok(LenientModalities(Some(ParsedModalities { input, output })))
            }
        }

        deserializer.deserialize_any(ModalitiesVisitor)
    }
}

/// Reads one reasoning option, returning `None` for an unknown or malformed
/// entry so its siblings survive.
struct LenientReasoningOption(Option<CatalogReasoningOption>);

impl<'de> Deserialize<'de> for LenientReasoningOption {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ReasoningOptionVisitor;

        impl<'de> Visitor<'de> for ReasoningOptionVisitor {
            type Value = LenientReasoningOption;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("any JSON value")
            }

            ignore_unexpected_json_kinds!(LenientReasoningOption(None); bool, ints, float, str, null, seq);

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut kind: Option<String> = None;
                let mut values: Vec<String> = Vec::new();
                let mut min: Option<u32> = None;
                while let Some(StrKey(key)) = map.next_key::<StrKey<'de>>()? {
                    match key.as_ref() {
                        "type" => kind = map.next_value::<LenientString>()?.0,
                        "values" => {
                            values = map
                                .next_value::<LenientStringArray>()?
                                .0
                                .unwrap_or_default();
                        }
                        "min" => min = map.next_value::<LenientTokenCount>()?.0,
                        _ => {
                            let _ = map.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                let option = match kind.as_deref() {
                    Some("toggle") => Some(CatalogReasoningOption::Toggle),
                    Some("effort") => {
                        // An effort control without any level says nothing a selector can
                        // offer, so it is dropped rather than stored empty.
                        (!values.is_empty()).then_some(CatalogReasoningOption::Effort { values })
                    }
                    Some("budget_tokens") => Some(CatalogReasoningOption::BudgetTokens { min }),
                    _ => None,
                };
                Ok(LenientReasoningOption(option))
            }
        }

        deserializer.deserialize_any(ReasoningOptionVisitor)
    }
}

/// Reads the `reasoning_options` array, dropping entries it cannot understand.
struct LenientReasoningOptions(Option<Vec<CatalogReasoningOption>>);

impl<'de> Deserialize<'de> for LenientReasoningOptions {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ReasoningOptionsVisitor;

        impl<'de> Visitor<'de> for ReasoningOptionsVisitor {
            type Value = LenientReasoningOptions;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("any JSON value")
            }

            ignore_unexpected_json_kinds!(LenientReasoningOptions(None); bool, ints, float, str, null, map);

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut options = Vec::new();
                while let Some(item) = seq.next_element::<LenientReasoningOption>()? {
                    if let Some(option) = item.0 {
                        options.push(option);
                    }
                }
                Ok(LenientReasoningOptions(Some(options)))
            }
        }

        deserializer.deserialize_any(ReasoningOptionsVisitor)
    }
}

/// Reads one model entry, dropping fields that are missing or mistyped.
struct LenientModel(Option<CatalogModel>);

impl<'de> Deserialize<'de> for LenientModel {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ModelVisitor;

        impl<'de> Visitor<'de> for ModelVisitor {
            type Value = LenientModel;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("any JSON value")
            }

            ignore_unexpected_json_kinds!(LenientModel(None); bool, ints, float, str, null, seq);

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut display_name = None;
                let mut family = None;
                let mut release_date = None;
                let mut limit = LenientLimit::default();
                let mut reasoning = None;
                let mut reasoning_options = None;
                let mut parsed_modalities: Option<ParsedModalities> = None;
                let mut temperature = None;
                let mut tool_call = None;
                let mut structured_output = None;
                let mut canonical_model_id = None;
                let mut status = None;

                while let Some(StrKey(key)) = map.next_key::<StrKey<'de>>()? {
                    match key.as_ref() {
                        "name" => display_name = map.next_value::<LenientString>()?.0,
                        "family" => family = map.next_value::<LenientString>()?.0,
                        "release_date" => release_date = map.next_value::<LenientString>()?.0,
                        "limit" => limit = map.next_value::<LenientLimit>()?,
                        "reasoning" => reasoning = map.next_value::<LenientBool>()?.0,
                        "reasoning_options" => {
                            reasoning_options = map.next_value::<LenientReasoningOptions>()?.0;
                        }
                        "modalities" => {
                            parsed_modalities = map.next_value::<LenientModalities>()?.0
                        }
                        "temperature" => temperature = map.next_value::<LenientBool>()?.0,
                        "tool_call" => tool_call = map.next_value::<LenientBool>()?.0,
                        "structured_output" => {
                            structured_output = map.next_value::<LenientBool>()?.0;
                        }
                        "canonical_model_id" => {
                            canonical_model_id = map.next_value::<LenientString>()?.0;
                        }
                        "status" => status = map.next_value::<LenientString>()?.0,
                        _ => {
                            let _ = map.next_value::<IgnoredAny>()?;
                        }
                    }
                }

                let (image_input, pdf_input, modalities) = match parsed_modalities {
                    Some(parsed) => {
                        let image_input = parsed
                            .input
                            .as_ref()
                            .map(|inputs| inputs.iter().any(|input| input == "image"));
                        let pdf_input = parsed
                            .input
                            .as_ref()
                            .map(|inputs| inputs.iter().any(|input| input == "pdf"));
                        let modalities = Some(CatalogModalities {
                            input: parsed.input.unwrap_or_default(),
                            output: parsed.output,
                        });
                        (image_input, pdf_input, modalities)
                    }
                    None => (None, None, None),
                };

                Ok(LenientModel(Some(CatalogModel {
                    id: String::new(),
                    display_name,
                    family,
                    release_date,
                    context_tokens: limit.context,
                    input_tokens: limit.input,
                    output_tokens: limit.output,
                    reasoning,
                    reasoning_options,
                    image_input,
                    pdf_input,
                    modalities,
                    temperature,
                    tool_call,
                    structured_output,
                    canonical_model_id,
                    status,
                    // `reasoning_options` is an advisory control list, not a declaration:
                    // the editor may offer its known effort values, but the Agent's wire
                    // spelling remains the user's explicit choice.
                    reasoning_efforts: None,
                })))
            }
        }

        deserializer.deserialize_any(ModelVisitor)
    }
}

struct LenientModelsMap(Option<BTreeMap<String, CatalogModel>>);

impl<'de> Deserialize<'de> for LenientModelsMap {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ModelsMapVisitor;

        impl<'de> Visitor<'de> for ModelsMapVisitor {
            type Value = LenientModelsMap;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("any JSON value")
            }

            ignore_unexpected_json_kinds!(LenientModelsMap(None); bool, ints, float, str, null, seq);

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut entries = BTreeMap::new();
                while let Some(model_id) = map.next_key::<String>()? {
                    let parsed = map.next_value::<LenientModel>()?;
                    if let Some(mut model) = parsed.0 {
                        model.id = model_id.clone();
                        entries.insert(model_id, model);
                    } else {
                        entries.remove(&model_id);
                    }
                }
                Ok(LenientModelsMap(Some(entries)))
            }
        }

        deserializer.deserialize_any(ModelsMapVisitor)
    }
}

struct ParsedProvider {
    name: Option<String>,
    api: Option<String>,
    doc: Option<String>,
    env: Vec<String>,
    npm: Option<String>,
    models: Option<BTreeMap<String, CatalogModel>>,
}

struct LenientProvider(Option<ParsedProvider>);

impl LenientProvider {
    fn into_catalog_provider(self, provider_id: &str) -> Option<CatalogProvider> {
        let parsed = self.0?;
        let models = parsed.models?;
        if models.is_empty() {
            return None;
        }
        Some(CatalogProvider {
            id: provider_id.to_string(),
            display_name: parsed.name.unwrap_or_else(|| provider_id.to_string()),
            api: parsed.api,
            doc: parsed.doc,
            env: parsed.env,
            npm: parsed.npm,
            models,
        })
    }
}

impl<'de> Deserialize<'de> for LenientProvider {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ProviderVisitor;

        impl<'de> Visitor<'de> for ProviderVisitor {
            type Value = LenientProvider;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("any JSON value")
            }

            ignore_unexpected_json_kinds!(LenientProvider(None); bool, ints, float, str, null, seq);

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut name = None;
                let mut api = None;
                let mut doc = None;
                let mut env = Vec::new();
                let mut npm = None;
                let mut models = None;

                while let Some(StrKey(key)) = map.next_key::<StrKey<'de>>()? {
                    match key.as_ref() {
                        "name" => name = map.next_value::<LenientString>()?.0,
                        "api" => api = map.next_value::<LenientString>()?.0,
                        "doc" => doc = map.next_value::<LenientString>()?.0,
                        "env" => {
                            env = map
                                .next_value::<LenientStringArray>()?
                                .0
                                .unwrap_or_default();
                        }
                        "npm" => npm = map.next_value::<LenientString>()?.0,
                        "models" => models = map.next_value::<LenientModelsMap>()?.0,
                        _ => {
                            let _ = map.next_value::<IgnoredAny>()?;
                        }
                    }
                }

                Ok(LenientProvider(Some(ParsedProvider {
                    name,
                    api,
                    doc,
                    env,
                    npm,
                    models,
                })))
            }
        }

        deserializer.deserialize_any(ProviderVisitor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn document() -> &'static str {
        r#"{
            "deepseek": {
                "id": "deepseek",
                "name": "DeepSeek",
                "api": "https://api.deepseek.com/v1",
                "doc": "https://api-docs.deepseek.com",
                "env": ["DEEPSEEK_API_KEY", 7],
                "npm": "@ai-sdk/deepseek",
                "models": {
                    "deepseek-chat": {
                        "name": "DeepSeek Chat",
                        "family": "deepseek",
                        "release_date": "2024-12-26",
                        "limit": {"context": 128000, "input": 64000, "output": 8192},
                        "reasoning": false,
                        "reasoning_options": [
                            {"type": "toggle"},
                            {"type": "effort", "values": ["low", "high"]},
                            {"type": "budget_tokens", "min": 1024}
                        ],
                        "tool_call": true,
                        "structured_output": true,
                        "temperature": true,
                        "status": "beta",
                        "canonical_model_id": "deepseek/deepseek-chat",
                        "modalities": {"input": ["text", "image"], "output": ["text"]},
                        "cost": {"input": 0.27, "output": 1.1}
                    },
                    "deepseek-reasoner": {
                        "limit": {"context": 64000},
                        "reasoning": true
                    },
                    "broken": "not an object"
                }
            },
            "empty": {"name": "Empty", "models": {}},
            "shapeless": "nope"
        }"#
    }

    #[test]
    fn a_document_is_read_into_providers_and_models() {
        let catalog = parse_catalog(document()).unwrap();
        assert_eq!(catalog.providers.len(), 1, "empty providers are dropped");
        let deepseek = catalog.provider("deepseek").unwrap();
        assert_eq!(deepseek.display_name, "DeepSeek");
        assert_eq!(deepseek.api.as_deref(), Some("https://api.deepseek.com/v1"));
        assert_eq!(
            deepseek.doc.as_deref(),
            Some("https://api-docs.deepseek.com")
        );
        assert_eq!(
            deepseek.env,
            vec!["DEEPSEEK_API_KEY".to_string()],
            "a non-string env entry is dropped"
        );
        assert_eq!(deepseek.npm.as_deref(), Some("@ai-sdk/deepseek"));
        assert_eq!(deepseek.models.len(), 2, "a malformed model is skipped");
        let chat = deepseek.model("deepseek-chat").unwrap();
        assert_eq!(chat.family.as_deref(), Some("deepseek"));
        assert_eq!(chat.release_date.as_deref(), Some("2024-12-26"));
        assert_eq!(chat.context_tokens, Some(128_000));
        assert_eq!(chat.input_tokens, Some(64_000));
        assert_eq!(chat.output_tokens, Some(8_192));
        assert_eq!(chat.reasoning, Some(false));
        assert_eq!(
            chat.reasoning_options,
            Some(vec![
                CatalogReasoningOption::Toggle,
                CatalogReasoningOption::Effort {
                    values: vec!["low".to_string(), "high".to_string()]
                },
                CatalogReasoningOption::BudgetTokens { min: Some(1_024) },
            ])
        );
        assert_eq!(chat.image_input, Some(true));
        assert_eq!(chat.pdf_input, Some(false));
        assert_eq!(
            chat.modalities,
            Some(CatalogModalities {
                input: vec!["text".to_string(), "image".to_string()],
                output: vec!["text".to_string()],
            })
        );
        assert_eq!(chat.temperature, Some(true));
        assert_eq!(chat.tool_call, Some(true));
        assert_eq!(chat.structured_output, Some(true));
        assert_eq!(
            chat.canonical_model_id.as_deref(),
            Some("deepseek/deepseek-chat")
        );
        assert_eq!(chat.status.as_deref(), Some("beta"));
        assert_eq!(
            deepseek.model("deepseek-reasoner").unwrap().context_tokens,
            Some(64_000)
        );
    }

    #[test]
    fn money_in_the_document_is_never_read_into_the_catalog() {
        let catalog = parse_catalog(
            r#"{"p":{"models":{"m":{"cost":{"input":0.27,"output":1.1},"limit":{"context":1000}}}}}"#,
        )
        .unwrap();
        let encoded = serde_json::to_string(&catalog).unwrap().to_lowercase();
        for forbidden in ["cost", "price", "currency", "amount", "usd", "micros"] {
            assert!(
                !encoded.contains(forbidden),
                "a parsed catalog must not carry `{forbidden}`: {encoded}"
            );
        }
    }

    #[test]
    fn a_mistyped_field_is_dropped_rather_than_failing_the_document() {
        let catalog = parse_catalog(
            r#"{"p":{
                "api":7,"doc":[],"env":"KEY","npm":{},
                "models":{"m":{
                    "limit":{"context":"huge","input":-1,"output":123},
                    "reasoning":"yes",
                    "family":7,
                    "release_date":42,
                    "reasoning_options":{"type":"toggle"},
                    "modalities":{"input":"image","output":[1,"text"]},
                    "tool_call":"yes",
                    "structured_output":1,
                    "canonical_model_id":[],
                    "status":9
                }}
            }}"#,
        )
        .unwrap();
        let provider = catalog.provider("p").unwrap();
        assert_eq!(provider.api, None);
        assert_eq!(provider.doc, None);
        assert!(provider.env.is_empty(), "a non-array env is dropped");
        assert_eq!(provider.npm, None);
        let model = provider.model("m").unwrap();
        // A context that is not a number is absent, not zero.
        assert_eq!(model.context_tokens, None);
        assert_eq!(model.input_tokens, None);
        assert_eq!(model.output_tokens, Some(123));
        assert_eq!(model.reasoning, None);
        assert_eq!(model.family, None);
        assert_eq!(model.release_date, None);
        assert_eq!(model.reasoning_options, None);
        // A non-array modality list does not become an empty capability: the
        // field is dropped, exactly as before.
        assert_eq!(model.image_input, None);
        assert_eq!(
            model.modalities,
            Some(CatalogModalities {
                input: Vec::new(),
                output: vec!["text".to_string()],
            })
        );
        assert_eq!(model.tool_call, None);
        assert_eq!(model.structured_output, None);
        assert_eq!(model.canonical_model_id, None);
        assert_eq!(model.status, None);
    }

    #[test]
    fn reasoning_options_keep_their_wire_shape_and_drop_bad_entries() {
        let catalog = parse_catalog(
            r#"{"p":{"models":{"m":{"reasoning_options":[
                {"type":"toggle"},
                {"type":"effort","values":["low",3,"high"]},
                {"type":"effort"},
                {"type":"budget_tokens","min":"1024"},
                {"type":"budget_tokens"},
                {"type":"unknown"},
                7
            ]}}}}"#,
        )
        .unwrap();
        let options = catalog
            .provider("p")
            .unwrap()
            .model("m")
            .unwrap()
            .reasoning_options
            .as_ref()
            .unwrap();
        assert_eq!(
            options,
            &vec![
                CatalogReasoningOption::Toggle,
                CatalogReasoningOption::Effort {
                    values: vec!["low".to_string(), "high".to_string()]
                },
                // The control is advertised even when its bound is mistyped or
                // absent; only the bound is dropped.
                CatalogReasoningOption::BudgetTokens { min: None },
                CatalogReasoningOption::BudgetTokens { min: None },
            ]
        );
        assert_eq!(
            serde_json::to_value(options).unwrap(),
            serde_json::json!([
                {"type": "toggle"},
                {"type": "effort", "values": ["low", "high"]},
                {"type": "budget_tokens"},
                {"type": "budget_tokens"}
            ])
        );
    }

    #[test]
    fn an_unusable_document_is_an_error_and_never_a_panic() {
        assert_eq!(
            parse_catalog("").unwrap_err(),
            CatalogFetchError::InvalidJson
        );
        assert_eq!(
            parse_catalog("{").unwrap_err(),
            CatalogFetchError::InvalidJson
        );
        assert_eq!(
            parse_catalog("{bad").unwrap_err(),
            CatalogFetchError::InvalidJson
        );
        assert_eq!(
            parse_catalog("[1, bad").unwrap_err(),
            CatalogFetchError::InvalidJson
        );
        assert_eq!(
            parse_catalog("null trailing").unwrap_err(),
            CatalogFetchError::InvalidJson
        );
        assert_eq!(
            parse_catalog("[]").unwrap_err(),
            CatalogFetchError::InvalidShape
        );
        assert_eq!(
            parse_catalog("null").unwrap_err(),
            CatalogFetchError::InvalidShape
        );
        assert_eq!(
            parse_catalog("123").unwrap_err(),
            CatalogFetchError::InvalidShape
        );
        assert_eq!(
            parse_catalog("\"str\"").unwrap_err(),
            CatalogFetchError::InvalidShape
        );
        assert_eq!(
            parse_catalog("true").unwrap_err(),
            CatalogFetchError::InvalidShape
        );
    }

    #[test]
    fn a_catalog_overflow_is_ignored_rather_than_truncated() {
        let catalog = parse_catalog(
            r#"{"p":{"models":{"m":{"limit":{"context":99999999999999999999,"input":99999999999999999999}}}}}"#,
        )
        .unwrap();
        let model = catalog.provider("p").unwrap().model("m").unwrap();
        assert_eq!(model.context_tokens, None);
        assert_eq!(model.input_tokens, None);
    }

    #[test]
    fn streaming_parser_matches_dom_reference_on_bundled_catalog() {
        use serde_json::Value;

        fn parse_dom_reference(body: &str) -> Result<Catalog, CatalogFetchError> {
            let value: Value =
                serde_json::from_str(body).map_err(|_| CatalogFetchError::InvalidJson)?;
            let providers = value.as_object().ok_or(CatalogFetchError::InvalidShape)?;
            let mut catalog = Catalog::default();
            for (provider_id, provider) in providers {
                let Some(models) = provider.get("models").and_then(Value::as_object) else {
                    continue;
                };
                let provider_name = provider
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or(provider_id.as_str());
                let mut entries = BTreeMap::new();
                for (model_id, model) in models {
                    if !model.is_object() {
                        continue;
                    }
                    let str_field =
                        |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
                    let tok = |v: Option<&Value>| {
                        v.and_then(Value::as_u64)
                            .and_then(|n| u32::try_from(n).ok())
                    };
                    let str_list = |v: Option<&Value>| {
                        v.and_then(Value::as_array)
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(Value::as_str)
                                    .map(str::to_string)
                                    .collect::<Vec<_>>()
                            })
                            .unwrap_or_default()
                    };
                    let limit = model.get("limit").unwrap_or(&Value::Null);
                    let modalities = model.get("modalities");
                    let input_mod = modalities.and_then(|m| m.get("input"));
                    let output_mod = modalities.and_then(|m| m.get("output"));
                    let reasoning_options = model
                        .get("reasoning_options")
                        .and_then(Value::as_array)
                        .map(|opts| {
                            opts.iter()
                                .filter_map(|v| match v.get("type").and_then(Value::as_str)? {
                                    "toggle" => Some(CatalogReasoningOption::Toggle),
                                    "effort" => {
                                        let values = str_list(v.get("values"));
                                        (!values.is_empty())
                                            .then_some(CatalogReasoningOption::Effort { values })
                                    }
                                    "budget_tokens" => Some(CatalogReasoningOption::BudgetTokens {
                                        min: tok(v.get("min")),
                                    }),
                                    _ => None,
                                })
                                .collect()
                        });
                    entries.insert(
                        model_id.clone(),
                        CatalogModel {
                            id: model_id.clone(),
                            display_name: str_field(model, "name"),
                            family: str_field(model, "family"),
                            release_date: str_field(model, "release_date"),
                            context_tokens: tok(limit.get("context")),
                            input_tokens: tok(limit.get("input")),
                            output_tokens: tok(limit.get("output")),
                            reasoning: model.get("reasoning").and_then(Value::as_bool),
                            reasoning_options,
                            image_input: input_mod
                                .and_then(Value::as_array)
                                .map(|xs| xs.iter().any(|x| x.as_str() == Some("image"))),
                            pdf_input: input_mod
                                .and_then(Value::as_array)
                                .map(|xs| xs.iter().any(|x| x.as_str() == Some("pdf"))),
                            modalities: modalities.is_some_and(Value::is_object).then(|| {
                                CatalogModalities {
                                    input: str_list(input_mod),
                                    output: str_list(output_mod),
                                }
                            }),
                            temperature: model.get("temperature").and_then(Value::as_bool),
                            tool_call: model.get("tool_call").and_then(Value::as_bool),
                            structured_output: model
                                .get("structured_output")
                                .and_then(Value::as_bool),
                            canonical_model_id: str_field(model, "canonical_model_id"),
                            status: str_field(model, "status"),
                            reasoning_efforts: None,
                        },
                    );
                }
                if !entries.is_empty() {
                    catalog.providers.insert(
                        provider_id.clone(),
                        CatalogProvider {
                            id: provider_id.clone(),
                            display_name: provider_name.to_string(),
                            api: provider
                                .get("api")
                                .and_then(Value::as_str)
                                .map(str::to_string),
                            doc: provider
                                .get("doc")
                                .and_then(Value::as_str)
                                .map(str::to_string),
                            env: provider
                                .get("env")
                                .and_then(Value::as_array)
                                .map(|arr| {
                                    arr.iter()
                                        .filter_map(Value::as_str)
                                        .map(str::to_string)
                                        .collect()
                                })
                                .unwrap_or_default(),
                            npm: provider
                                .get("npm")
                                .and_then(Value::as_str)
                                .map(str::to_string),
                            models: entries,
                        },
                    );
                }
            }
            Ok(catalog)
        }

        let bundled = include_str!("../assets/models-dev-bundled.json");
        let streamed = parse_catalog(bundled).expect("streaming parse succeeds");
        let reference = parse_dom_reference(bundled).expect("DOM reference parse succeeds");
        assert_eq!(streamed, reference);
        assert_eq!(
            parse_catalog(document()).unwrap(),
            parse_dom_reference(document()).unwrap()
        );
    }
}
