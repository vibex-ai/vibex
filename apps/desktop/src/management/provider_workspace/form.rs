//! The one Provider form, and the scope that decides which record it writes.
//!
//! The Providers page used to answer "new Provider" and "edit a Provider" with
//! two different forms and two different drafts. They drifted: note and website
//! only existed on one of them, per-protocol addresses only on the other, and
//! the route-groups-only switch had two writers of which the form always wrote
//! the stale one back. The page now has one draft and one body; a scope says
//! whether it is creating a record or replacing an existing one.

use super::*;

/// Which record the open Provider form is describing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::management) enum ProviderEditorScope {
    /// A new shared record. There is no id and no revision yet.
    Create,
    /// The saved record under the Settings tab, at the revision it was loaded.
    Shared {
        id: vibex_core::ModelProviderProfileId,
        revision: i64,
    },
}

/// The Provider form's draft.
///
/// Every field the form can write lives here so the same body can serve both
/// scopes. Fields a scope cannot use stay empty rather than being mirrored into
/// a second struct: the API Key is only collected while creating (a saved
/// Provider adds Keys on its own tab), and the enabled-model list is only a
/// text field while creating (a saved Provider edits models on its Models tab).
pub(in crate::management) struct ProviderDraft {
    pub(in crate::management) scope: ProviderEditorScope,
    pub(in crate::management) name: Entity<InputState>,
    pub(in crate::management) note: Entity<InputState>,
    pub(in crate::management) website_url: Entity<InputState>,
    pub(in crate::management) base_url: Entity<InputState>,
    /// One address per protocol. The request address above stays the
    /// provider-wide fallback a protocol without an override uses.
    pub(in crate::management) protocol_base_urls:
        Vec<(vibex_core::ProviderModelWireApi, Entity<InputState>)>,
    pub(in crate::management) protocol_open: bool,
    pub(in crate::management) api_key: Entity<InputState>,
    pub(in crate::management) models: Entity<InputState>,
    pub(in crate::management) default_model: Entity<InputState>,
    pub(in crate::management) models_url: Entity<InputState>,
    pub(in crate::management) auth_url: Entity<InputState>,
    pub(in crate::management) proxy_endpoint_url: Entity<InputState>,
    pub(in crate::management) proxy_url: Entity<InputState>,
    pub(in crate::management) proxy_disabled: bool,
    pub(in crate::management) headers: Entity<TextareaState>,
    pub(in crate::management) headers_open: bool,
    pub(in crate::management) catalog_id: Entity<InputState>,
    pub(in crate::management) icon: Entity<InputState>,
    pub(in crate::management) category: Option<String>,
    pub(in crate::management) only_through_groups: bool,
    pub(in crate::management) error: Option<String>,
    pub(in crate::management) name_error: Option<String>,
    pub(in crate::management) base_url_error: Option<String>,
    pub(in crate::management) models_error: Option<String>,
    pub(in crate::management) endpoint_error: Option<String>,
}

impl ProviderDraft {
    pub(in crate::management) fn new(
        window: &mut Window,
        cx: &mut Context<ManagementCenter>,
    ) -> Self {
        Self {
            scope: ProviderEditorScope::Create,
            name: cx.new(|cx| {
                InputState::new(window, cx).placeholder(management_locale_text(
                    "Provider name",
                    "供应商名称",
                    "供應商名稱",
                ))
            }),
            note: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(management_locale_text("Note", "备注", "備註"))
            }),
            website_url: cx
                .new(|cx| InputState::new(window, cx).placeholder("https://provider.example")),
            base_url: cx
                .new(|cx| InputState::new(window, cx).placeholder("https://api.example.com/v1")),
            protocol_base_urls: Vec::new(),
            protocol_open: false,
            api_key: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(PROVIDER_API_KEY_PLACEHOLDER)
                    .masked(true)
            }),
            models: cx.new(|cx| {
                InputState::new(window, cx).placeholder(management_locale_text(
                    "model-a, model-b",
                    "模型 A, 模型 B",
                    "模型 A, 模型 B",
                ))
            }),
            default_model: cx.new(|cx| {
                InputState::new(window, cx).placeholder(management_locale_text(
                    "default model",
                    "默认模型",
                    "預設模型",
                ))
            }),
            models_url: cx.new(|cx| {
                InputState::new(window, cx).placeholder(management_locale_text(
                    "models endpoint",
                    "模型列表地址",
                    "模型清單位址",
                ))
            }),
            auth_url: cx.new(|cx| {
                InputState::new(window, cx).placeholder(management_locale_text(
                    "auth endpoint",
                    "认证地址",
                    "認證位址",
                ))
            }),
            proxy_endpoint_url: cx.new(|cx| {
                InputState::new(window, cx).placeholder(management_locale_text(
                    "proxy service",
                    "代理服务地址",
                    "代理服務位址",
                ))
            }),
            proxy_url: cx
                .new(|cx| InputState::new(window, cx).placeholder("http://127.0.0.1:7890")),
            proxy_disabled: false,
            headers: cx.new(|cx| {
                // The draft opens on the empty object rather than a blank
                // textarea: `{}` is what the field parses on save, and an
                // empty field only reads as valid after the user guesses that
                // shape. A preset or a saved record overwrites it when it has
                // headers of its own.
                TextareaState::new(window, cx)
                    .default_value(PROVIDER_HEADERS_EMPTY_OBJECT)
                    .placeholder(management_locale_text(
                        "{\n  \"X-Header\": \"value\"\n}",
                        "{\n  \"X-Header\": \"值\"\n}",
                        "{\n  \"X-Header\": \"值\"\n}",
                    ))
            }),
            headers_open: false,
            catalog_id: cx.new(|cx| {
                InputState::new(window, cx).placeholder(management_locale_text(
                    "models.dev id",
                    "models.dev ID",
                    "models.dev ID",
                ))
            }),
            icon: cx.new(|cx| {
                InputState::new(window, cx).placeholder(management_locale_text(
                    "icon key",
                    "图标 key",
                    "圖示 key",
                ))
            }),
            category: None,
            only_through_groups: false,
            error: None,
            name_error: None,
            base_url_error: None,
            models_error: None,
            endpoint_error: None,
        }
    }

    /// Empties every field and its messages, for a fresh create.
    #[cfg(test)]
    pub(in crate::management) fn reset(
        &mut self,
        window: &mut Window,
        cx: &mut Context<ManagementCenter>,
    ) {
        self.scope = ProviderEditorScope::Create;
        for input in [
            &self.name,
            &self.note,
            &self.website_url,
            &self.base_url,
            &self.models,
            &self.default_model,
            &self.models_url,
            &self.auth_url,
            &self.proxy_endpoint_url,
            &self.proxy_url,
            &self.catalog_id,
            &self.icon,
        ]
        .into_iter()
        .chain(self.protocol_base_urls.iter().map(|(_, input)| input))
        {
            input.update(cx, |state, cx| state.set_value("", window, cx));
        }
        self.api_key.update(cx, |state, cx| {
            state.set_masked(true, window, cx);
            state.set_placeholder(PROVIDER_API_KEY_PLACEHOLDER, window, cx);
            state.set_value("", window, cx);
        });
        self.headers.update(cx, |state, cx| {
            state.set_value(PROVIDER_HEADERS_EMPTY_OBJECT, window, cx)
        });
        self.protocol_open = false;
        self.proxy_disabled = false;
        self.headers_open = false;
        self.category = None;
        self.only_through_groups = false;
        self.error = None;
        self.name_error = None;
        self.base_url_error = None;
        self.models_error = None;
        self.endpoint_error = None;
    }

    /// Rebuilds the per-protocol address fields for the protocols a record
    /// declares, keeping any value already entered for one of them.
    ///
    /// A record may publish several protocols, and a protocol it does not
    /// publish yet still has to be enterable: the field set is therefore every
    /// protocol the editor offers, not only the saved ones.
    pub(in crate::management) fn rebuild_protocol_fields(
        &mut self,
        values: &BTreeMap<String, String>,
        window: &mut Window,
        cx: &mut Context<ManagementCenter>,
    ) {
        self.protocol_base_urls.clear();
        for wire_api in provider_form_wire_apis() {
            let key = wire_api.protocol_base_url_option_key();
            let value = values.get(&key).cloned().unwrap_or_default();
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(value)
                    .placeholder("https://provider.example")
            });
            self.protocol_base_urls.push((wire_api, input));
        }
    }
}

/// The protocols the shared record can hold an address for.
///
/// A shared Provider is not narrowed to one Agent's interfaces, so every
/// protocol the runtime knows is offered rather than the selected Agent's
/// subset.
fn provider_form_wire_apis() -> Vec<vibex_core::ProviderModelWireApi> {
    vibex_core::ProviderModelWireApi::ALL.to_vec()
}
