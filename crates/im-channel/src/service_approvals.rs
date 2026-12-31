use super::*;

impl ImChannelService {
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn apply_resolution(
        &self,
        event: &ImInboundEvent,
        runtime: &ChannelRuntime,
        binding: &ImBindingRecord,
        request: &PermissionRequest,
        answer: &TextApprovalTarget,
        principal: &ImPrincipalRecord,
        card_id: Option<&str>,
    ) -> VibexResult<String> {
        // Only an exact option or "any of several refusals" reaches here; the
        // latter leaves the narrowest-first deny to the runtime.
        let (response, provider_resolution_id) = match answer {
            TextApprovalTarget::Option(option) => (option.response, Some(option.option_id.clone())),
            TextApprovalTarget::AnyDeny => (PermissionResponseKind::Deny, None),
            TextApprovalTarget::Ambiguous => {
                return Err(VibexError::validation(
                    "permission_response_option_ambiguous",
                    "this request offers more than one option of that kind; choose the exact option",
                ));
            }
            TextApprovalTarget::Unavailable => {
                return Err(VibexError::validation(
                    "permission_response_option_invalid",
                    "the selected permission response is not available for this request",
                ));
            }
        };
        let resolution = PermissionResolution {
            request_id: request.id.clone(),
            session_id: request.session_id.clone(),
            response,
            responder_device_id: None,
            provider_resolution_id,
            responder: Some(vibex_core::ApprovalResponder::Human),
            note: Some(format!(
                "via IM channel ({}, {})",
                principal.display_name,
                principal.principal_id.as_str()
            )),
            resolved_at_ms: unix_timestamp_ms(),
        };
        self.inner
            .agent
            .resolve_permission(ResolvePermissionRequest {
                session_id: request.session_id.clone(),
                request_id: request.id.clone(),
                resolution,
            })
            .await?;
        // The row keeps a stable word so a locale change never rewrites history;
        // only the chat text is translated.
        let stored = match response {
            PermissionResponseKind::Approve => "approved",
            PermissionResponseKind::Deny => "denied",
            PermissionResponseKind::AlwaysAllowForSession => "always_allowed",
        };
        let status = render::approval_result(self.locale(event), response);
        let conn = self.open()?;
        if let Some(card_id) = card_id.filter(|id| !id.is_empty()) {
            ImApprovalCardRepository::set_status(&conn, card_id, stored, unix_timestamp_ms())?;
            ImActionRepository::invalidate_for_card(&conn, card_id, unix_timestamp_ms())?;
        }
        let cards = ImApprovalCardRepository::list_for_request(
            &conn,
            &request.session_id,
            request.id.as_str(),
        )?;
        for card in cards {
            ImApprovalCardRepository::set_status(
                &conn,
                &card.card_id,
                stored,
                unix_timestamp_ms(),
            )?;
            ImActionRepository::invalidate_for_card(&conn, &card.card_id, unix_timestamp_ms())?;
            if let Some(message_id) = card.external_message_id.as_deref() {
                let _ = runtime
                    .outbox
                    .edit(
                        ImTarget {
                            chat_id: binding.external_chat_id.clone(),
                            thread_key: binding.thread_key.clone(),
                        },
                        message_id.to_string(),
                        format!("{status} · {}", request.title),
                        false,
                        OutboundPriority::Normal,
                    )
                    .await;
            }
        }
        let _ = event;
        Ok(format!("{status} · {}", request.title))
    }

    pub(super) async fn send_approval_card(
        &self,
        binding: &ImBindingRecord,
        request: &PermissionRequest,
        sequence: i64,
    ) -> VibexResult<()> {
        let conn = self.open()?;
        let existing_card = ImApprovalCardRepository::get_by_request(
            &conn,
            &binding.binding_id,
            request.id.as_str(),
        )?;
        if let Some(card) = existing_card.as_ref()
            && (card.external_message_id.is_some() || card.status != "pending")
        {
            return Ok(());
        }
        let Some(runtime) = self
            .inner
            .channels
            .read()
            .await
            .get(&binding.channel_id)
            .cloned()
        else {
            return Ok(());
        };
        let card_id = existing_card
            .as_ref()
            .map(|card| card.card_id.clone())
            .unwrap_or_else(|| format!("imcard_{}", Uuid::new_v4().simple()));
        let now = unix_timestamp_ms();
        ImApprovalCardRepository::upsert(
            &conn,
            &ImApprovalCardRecord {
                card_id: card_id.clone(),
                binding_id: binding.binding_id.clone(),
                session_id: binding.session_id.clone(),
                request_id: request.id.as_str().to_string(),
                external_message_id: None,
                status: "pending".to_string(),
                created_at_ms: existing_card
                    .as_ref()
                    .map(|card| card.created_at_ms)
                    .unwrap_or(now),
                updated_at_ms: now,
            },
        )?;
        if existing_card.is_some() {
            ImActionRepository::invalidate_for_card(&conn, &card_id, now)?;
        }
        let mut buttons = Vec::new();
        let mut codes = Vec::new();
        // One button per option the provider offers, under the provider's own
        // label, like Desktop, Mobile and the TUI. Two options can share a kind
        // (plan approval offers "auto" and "bypass permissions" as two
        // always-allow options), so a button per kind would hide one of them
        // and answer for the other.
        for option in &request.response_options {
            let choice = ApprovalChoice::of(option.response);
            let label = approval_button_label(option);
            let action_id = ImActionId::new();
            let short_code = action_short_code(&action_id);
            let payload = ApprovalActionPayload {
                request_id: request.id.as_str().to_string(),
                option_id: option.option_id.clone(),
                choice: choice.as_str().to_string(),
            };
            ImActionRepository::insert(
                &conn,
                &ImActionRecord {
                    action_id: action_id.clone(),
                    short_code: short_code.clone(),
                    card_id: Some(card_id.clone()),
                    channel_id: binding.channel_id.clone(),
                    binding_id: binding.binding_id.clone(),
                    kind: choice.as_str().to_string(),
                    payload_json: serde_json::to_string(&payload).map_err(|_| {
                        VibexError::validation(
                            "im_action_payload_invalid",
                            "approval action payload could not be encoded",
                        )
                    })?,
                    expires_at_ms: request
                        .expires_at_ms
                        .unwrap_or_else(|| now.saturating_add(PAIRING_TTL_MS)),
                    consumed_at_ms: None,
                    consumed_by_principal_id: None,
                    created_at_ms: now,
                },
            )?;
            buttons.push(ImButton {
                action_id,
                label: format!("{label} ({short_code})"),
            });
            let full_label = match option.label.trim() {
                "" => label,
                full => render::truncate(full, 200),
            };
            codes.push(format!("{full_label}: {short_code}"));
        }
        if buttons.is_empty() {
            return Ok(());
        }
        let mut text =
            render::permission_text(request, self.locale_for_channel(&binding.channel_id));
        for code in &codes {
            text.push('\n');
            text.push_str(code);
        }
        let target = ImTarget {
            chat_id: binding.external_chat_id.clone(),
            thread_key: binding.thread_key.clone(),
        };
        // The card is the one message a user must be able to act on later, so it
        // outranks a progress reply when the provider is rate limiting us.
        if let Ok(sent) = runtime
            .outbox
            .send(target, text, buttons, false, OutboundPriority::Critical)
            .await
        {
            ImApprovalCardRepository::set_message_id(
                &conn,
                &card_id,
                &sent.message_id,
                unix_timestamp_ms(),
            )?;
        }
        ImBindingRepository::set_delivered_sequence(
            &conn,
            &binding.binding_id,
            sequence,
            unix_timestamp_ms(),
        )?;
        Ok(())
    }

    pub(super) async fn update_approval_cards(
        &self,
        session_id: &VibexSessionId,
        request_id: &str,
        response: PermissionResponseKind,
    ) -> VibexResult<()> {
        let conn = self.open()?;
        let cards = ImApprovalCardRepository::list_for_request(&conn, session_id, request_id)?;
        let stored = match response {
            PermissionResponseKind::Approve => "approved",
            PermissionResponseKind::Deny => "denied",
            PermissionResponseKind::AlwaysAllowForSession => "always_allowed",
        };
        for card in cards {
            ImApprovalCardRepository::set_status(
                &conn,
                &card.card_id,
                stored,
                unix_timestamp_ms(),
            )?;
            ImActionRepository::invalidate_for_card(&conn, &card.card_id, unix_timestamp_ms())?;
            let Some(binding) = ImBindingRepository::get(&conn, &card.binding_id)? else {
                continue;
            };
            if let Some(message_id) = card.external_message_id.as_deref()
                && let Some(runtime) = self
                    .inner
                    .channels
                    .read()
                    .await
                    .get(&binding.channel_id)
                    .cloned()
            {
                let _ = runtime
                    .outbox
                    .edit(
                        ImTarget {
                            chat_id: binding.external_chat_id.clone(),
                            thread_key: binding.thread_key.clone(),
                        },
                        message_id.to_string(),
                        format!(
                            "{} · {request_id}",
                            render::approval_result(
                                self.locale_for_channel(&binding.channel_id),
                                response
                            )
                        ),
                        false,
                        OutboundPriority::Normal,
                    )
                    .await;
            }
        }
        Ok(())
    }
}

impl ImChannelService {
    /// Posts an elicitation the chat can answer, or points at Vibex when it
    /// cannot.
    ///
    /// The decision of what counts as simple lives in [`crate::elicitation`];
    /// this only turns it into a card, records one action per button, and keeps
    /// the request id so a later resolution can retire the card.
    pub(super) async fn send_elicitation(
        &self,
        binding: &ImBindingRecord,
        request: &vibex_core::ElicitationRequest,
    ) -> VibexResult<()> {
        let Some(runtime) = self
            .inner
            .channels
            .read()
            .await
            .get(&binding.channel_id)
            .cloned()
        else {
            return Ok(());
        };
        let locale = self.locale_for_channel(&binding.channel_id);
        let Some(form) = crate::elicitation::SimpleForm::of(request) else {
            let text = match locale {
                crate::i18n::ImLocale::En => format!(
                    "The Agent needs an answer: {}\nThis form has more than one field, so open Vibex to answer it.",
                    request.message.trim()
                ),
                crate::i18n::ImLocale::ZhCn => format!(
                    "Agent 需要你回答：{}\n这张表单不止一个字段，请打开 Vibex 回答。",
                    request.message.trim()
                ),
                crate::i18n::ImLocale::ZhTw => format!(
                    "Agent 需要你回答：{}\n這張表單不只一個欄位，請開啟 Vibex 回答。",
                    request.message.trim()
                ),
            };
            self.send_to_binding(binding, &text).await?;
            return Ok(());
        };
        let prompt = crate::elicitation::prompt(request, &form, locale);
        let conn = self.open()?;
        let now = unix_timestamp_ms();
        let mut buttons = Vec::new();
        for choice in prompt.choices {
            let action_id = ImActionId::new();
            let payload = ElicitationActionPayload {
                request_id: request.id.as_str().to_string(),
                value: choice.value,
            };
            ImActionRepository::insert(
                &conn,
                &ImActionRecord {
                    action_id: action_id.clone(),
                    short_code: action_short_code(&action_id),
                    // No approval card row: an elicitation is not a permission,
                    // and the request id in the payload is enough to close it.
                    card_id: None,
                    channel_id: binding.channel_id.clone(),
                    binding_id: binding.binding_id.clone(),
                    kind: format!("{ELICITATION_ACTION_PREFIX}{}", request.id.as_str()),
                    payload_json: serde_json::to_string(&payload).map_err(|_| {
                        VibexError::validation(
                            "im_action_payload_invalid",
                            "elicitation action payload could not be encoded",
                        )
                    })?,
                    expires_at_ms: now.saturating_add(PAIRING_TTL_MS),
                    consumed_at_ms: None,
                    consumed_by_principal_id: None,
                    created_at_ms: now,
                },
            )?;
            buttons.push(ImButton {
                action_id,
                label: choice.label,
            });
        }
        let target = ImTarget {
            chat_id: binding.external_chat_id.clone(),
            thread_key: binding.thread_key.clone(),
        };
        runtime
            .outbox
            .send(
                target,
                prompt.text,
                buttons,
                false,
                OutboundPriority::Critical,
            )
            .await
            .map_err(im_error_to_vibex)?;
        Ok(())
    }

    /// Resolves an elicitation through a button press.
    pub(super) async fn apply_elicitation_choice(
        &self,
        event: &ImInboundEvent,
        runtime: &ChannelRuntime,
        binding: &ImBindingRecord,
        principal: &ImPrincipalRecord,
        request: &vibex_core::ElicitationRequest,
        value: &str,
    ) -> VibexResult<String> {
        let locale = self.locale(event);
        let Some(form) = crate::elicitation::SimpleForm::of(request) else {
            return Ok(locale
                .text(
                    "This question can only be answered in Vibex.",
                    "这个问题只能在 Vibex 里回答。",
                    "這個問題只能在 Vibex 裡回答。",
                )
                .to_string());
        };
        let Some(resolution) = crate::elicitation::resolution_for_choice(request, &form, value)
        else {
            return Ok(locale
                .text(
                    "That answer is no longer available.",
                    "这个回答已失效。",
                    "這個回答已失效。",
                )
                .to_string());
        };
        self.inner
            .agent
            .resolve_elicitation(vibex_core::ResolveElicitationRequest {
                session_id: request.session_id.clone(),
                request_id: request.id.clone(),
                resolution,
            })
            .await?;
        let conn = self.open()?;
        self.audit(
            &conn,
            &binding.channel_id,
            Some(&principal.principal_id),
            "elicitation_answered",
            Some("elicitation"),
            Some(request.id.as_str()),
            "allowed",
            Some(&format!("value={value}")),
        )?;
        let _ = (event, runtime);
        Ok("Answered.".to_string())
    }

    /// Retires the cards for one elicitation once it is resolved anywhere.
    pub(super) async fn close_elicitation(&self, request_id: &str) -> VibexResult<()> {
        let conn = self.open()?;
        let since = unix_timestamp_ms();
        // The action rows are the only place the request id is indexed, and an
        // unanswered card should not stay tappable.
        let mut statement = conn
            .prepare(
                "SELECT action_id FROM im_actions
                 WHERE kind = ?1 AND consumed_at_ms IS NULL",
            )
            .map_err(|_| {
                VibexError::storage("im_action_lookup_failed", "IM action lookup failed")
            })?;
        let kind = format!("{ELICITATION_ACTION_PREFIX}{request_id}");
        let action_ids = statement
            .query_map([kind], |row| row.get::<_, String>(0))
            .map_err(|_| VibexError::storage("im_action_lookup_failed", "IM action lookup failed"))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| {
                VibexError::storage("im_action_lookup_failed", "IM action lookup failed")
            })?;
        for action_id in action_ids {
            if let Ok(action_id) = ImActionId::parse(action_id) {
                let _ = ImActionRepository::invalidate_for_card(&conn, action_id.as_str(), since);
            }
        }
        Ok(())
    }

    /// Delivers a declarative Agent UI surface to an IM chat.
    ///
    /// Display-only surfaces render as plain fallback Markdown. Waiting
    /// interactive surfaces with simple buttons or a single choice field get
    /// native inline action buttons; multi-field forms include a concise note
    /// directing the user to reply in chat or open Vibex.
    pub(super) async fn send_ui_surface(
        &self,
        binding: &ImBindingRecord,
        surface: &vibex_core::UiSurfacePayload,
    ) -> VibexResult<()> {
        let Some(runtime) = self
            .inner
            .channels
            .read()
            .await
            .get(&binding.channel_id)
            .cloned()
        else {
            return Ok(());
        };
        let locale = self.locale_for_channel(&binding.channel_id);
        let mut text = surface.fallback_markdown.trim().to_string();
        if text.is_empty() {
            text = format!("**{}**", surface.title);
        } else if !surface.title.trim().is_empty() && !text.contains(surface.title.trim()) {
            text = format!("**{}**\n\n{text}", surface.title.trim());
        }
        if surface.mode == vibex_core::UiSurfaceMode::Html
            && surface.status != vibex_core::UiSurfaceStatus::Waiting
        {
            if let Ok(Some(png_bytes)) = self
                .inner
                .agent
                .read_ui_surface_snapshot_bytes(&binding.session_id, &surface.surface_id)
                .await
                && !png_bytes.is_empty()
            {
                let target = ImTarget {
                    chat_id: binding.external_chat_id.clone(),
                    thread_key: binding.thread_key.clone(),
                };
                let filename = format!("{}.png", surface.surface_id.as_str());
                if runtime
                    .outbox
                    .send_image(
                        target,
                        png_bytes,
                        filename,
                        text.clone(),
                        Vec::new(),
                        OutboundPriority::Critical,
                    )
                    .await
                    .is_ok()
                {
                    return Ok(());
                }
            }
            self.send_to_binding(binding, &text).await?;
            return Ok(());
        }
        if surface.status != vibex_core::UiSurfaceStatus::Waiting {
            self.send_to_binding(binding, &text).await?;
            return Ok(());
        }

        let mut button_specs = extract_im_ui_surface_buttons(surface);
        if button_specs.is_empty() {
            let note = locale.text(
                "\n\nThis form has multiple fields. Reply directly in chat or open Vibex to complete it.",
                "\n\n这张表单包含多个字段，可直接在聊天中回复，或打开 Vibex 填写提交。",
                "\n\n這張表單包含多個欄位，可直接在聊天中回覆，或開啟 Vibex 填寫提交。",
            );
            text.push_str(note);
        }
        button_specs.push((
            locale.text("Dismiss", "关闭", "關閉").to_string(),
            UiSurfaceImButtonKind::Dismiss,
        ));

        let conn = self.open()?;
        let now = unix_timestamp_ms();
        let mut buttons = Vec::with_capacity(button_specs.len());
        for (label, button_kind) in button_specs {
            let action_id = ImActionId::new();
            let payload = UiSurfaceActionButtonPayload {
                surface_id: surface.surface_id.as_str().to_string(),
                revision: surface.revision,
                kind: button_kind,
            };
            ImActionRepository::insert(
                &conn,
                &ImActionRecord {
                    action_id: action_id.clone(),
                    short_code: action_short_code(&action_id),
                    card_id: None,
                    channel_id: binding.channel_id.clone(),
                    binding_id: binding.binding_id.clone(),
                    kind: format!("{UI_SURFACE_ACTION_PREFIX}{}", surface.surface_id.as_str()),
                    payload_json: serde_json::to_string(&payload).map_err(|_| {
                        VibexError::validation(
                            "im_action_payload_invalid",
                            "UI surface action payload could not be encoded",
                        )
                    })?,
                    expires_at_ms: now.saturating_add(PAIRING_TTL_MS),
                    consumed_at_ms: None,
                    consumed_by_principal_id: None,
                    created_at_ms: now,
                },
            )?;
            buttons.push(ImButton { action_id, label });
        }

        let target = ImTarget {
            chat_id: binding.external_chat_id.clone(),
            thread_key: binding.thread_key.clone(),
        };
        runtime
            .outbox
            .send(target, text, buttons, false, OutboundPriority::Critical)
            .await
            .map_err(im_error_to_vibex)?;
        Ok(())
    }

    pub(super) async fn apply_ui_surface_action(
        &self,
        event: &ImInboundEvent,
        binding: &ImBindingRecord,
        principal: &ImPrincipalRecord,
        payload: &UiSurfaceActionButtonPayload,
    ) -> VibexResult<String> {
        let locale = self.locale(event);
        let surface_id = vibex_core::UiSurfaceId::parse(payload.surface_id.clone())?;
        let (audit_action, response_text) = match &payload.kind {
            UiSurfaceImButtonKind::Submit {
                action_id,
                label,
                field_name,
                field_value,
            } => {
                let mut values = std::collections::BTreeMap::new();
                if let (Some(name), Some(value)) = (field_name, field_value) {
                    values.insert(name.clone(), serde_json::Value::String(value.clone()));
                }
                self.inner
                    .agent
                    .submit_ui_surface(vibex_core::SubmitUiSurfaceRequest {
                        session_id: binding.session_id.clone(),
                        surface_id: surface_id.clone(),
                        revision: payload.revision,
                        action_id: action_id.clone(),
                        label: label.clone(),
                        values,
                        actor_device_id: None,
                    })
                    .await?;
                (
                    "ui_surface_submitted",
                    locale
                        .text("Submitted.", "已提交。", "已提交。")
                        .to_string(),
                )
            }
            UiSurfaceImButtonKind::Dismiss => {
                self.inner
                    .agent
                    .dismiss_ui_surface(vibex_core::DismissUiSurfaceRequest {
                        session_id: binding.session_id.clone(),
                        surface_id: surface_id.clone(),
                        revision: payload.revision,
                        reason: Some("im_dismissed".to_string()),
                        actor_device_id: None,
                    })
                    .await?;
                (
                    "ui_surface_dismissed",
                    locale
                        .text("Dismissed.", "已关闭。", "已關閉。")
                        .to_string(),
                )
            }
        };
        self.close_ui_surface(surface_id.as_str()).await?;
        let conn = self.open()?;
        self.audit(
            &conn,
            &binding.channel_id,
            Some(&principal.principal_id),
            audit_action,
            Some("ui_surface"),
            Some(surface_id.as_str()),
            "allowed",
            None,
        )?;
        Ok(response_text)
    }

    pub(super) async fn close_ui_surface(&self, surface_id: &str) -> VibexResult<()> {
        let conn = self.open()?;
        let since = unix_timestamp_ms();
        let mut statement = conn
            .prepare(
                "SELECT action_id FROM im_actions
                 WHERE kind = ?1 AND consumed_at_ms IS NULL",
            )
            .map_err(|_| {
                VibexError::storage("im_action_lookup_failed", "IM action lookup failed")
            })?;
        let kind = format!("{UI_SURFACE_ACTION_PREFIX}{surface_id}");
        let action_ids = statement
            .query_map([kind], |row| row.get::<_, String>(0))
            .map_err(|_| VibexError::storage("im_action_lookup_failed", "IM action lookup failed"))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| {
                VibexError::storage("im_action_lookup_failed", "IM action lookup failed")
            })?;
        for action_id in action_ids {
            if let Ok(action_id) = ImActionId::parse(action_id) {
                let _ = ImActionRepository::invalidate_for_card(&conn, action_id.as_str(), since);
            }
        }
        Ok(())
    }
}

fn extract_im_ui_surface_buttons(
    surface: &vibex_core::UiSurfacePayload,
) -> Vec<(String, UiSurfaceImButtonKind)> {
    let Some(spec) = &surface.spec else {
        return Vec::new();
    };
    let field_count = spec.input_field_count();
    if field_count == 0 {
        let buttons = spec.buttons();
        if !buttons.is_empty() && buttons.len() <= 8 {
            return buttons
                .into_iter()
                .map(|(action_id, label, _kind, _submit)| {
                    (
                        label.to_string(),
                        UiSurfaceImButtonKind::Submit {
                            action_id: Some(action_id.to_string()),
                            label: Some(label.to_string()),
                            field_name: None,
                            field_value: None,
                        },
                    )
                })
                .collect();
        }
    } else if field_count == 1
        && let Some((field_name, options)) = find_single_select(&spec.root)
        && !options.is_empty()
        && options.len() <= 8
    {
        return options
            .iter()
            .map(|opt| {
                (
                    opt.label.clone(),
                    UiSurfaceImButtonKind::Submit {
                        action_id: None,
                        label: Some(opt.label.clone()),
                        field_name: Some(field_name.to_string()),
                        field_value: Some(opt.value.clone()),
                    },
                )
            })
            .collect();
    }
    Vec::new()
}

fn find_single_select(node: &vibex_core::UiNode) -> Option<(&str, &[vibex_core::UiOption])> {
    match &node.kind {
        vibex_core::UiNodeKind::Select {
            state_key, options, ..
        } => Some((state_key.as_str(), options.as_slice())),
        vibex_core::UiNodeKind::Stack { children, .. }
        | vibex_core::UiNodeKind::Grid { children, .. }
        | vibex_core::UiNodeKind::Section { children, .. } => {
            children.iter().find_map(find_single_select)
        }
        _ => None,
    }
}

pub(super) const ACTION_FORGE_MERGE_APPROVE: &str = "forge:merge:approve";
pub(super) const ACTION_FORGE_COMMENT_APPROVE: &str = "forge:comment:approve";
pub(super) const ACTION_FORGE_CLEANUP_APPROVE: &str = "forge:cleanup:approve";
pub(super) const ACTION_FORGE_CLEANUP_KEEP: &str = "forge:cleanup:keep";
pub(super) const ACTION_FORGE_DENY: &str = "forge:deny";
pub(super) const ACTION_CLOUD_APPROVAL_DECIDE: &str = "cloud_assistant:approval:decide";
pub(super) const ACTION_CLOUD_HANDOFF_CONSENT: &str = "cloud_assistant:handoff:consent";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CloudApprovalActionPayload {
    ticket_id: String,
    option_id: String,
    label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CloudHandoffConsentActionPayload {
    handoff_id: String,
    decision: vibex_core::CloudAssistantHandoffConsentDecision,
    target_bot_name: String,
    title: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ForgeMergeActionPayload {
    idempotency_key: String,
    input: vibex_core::MergeChangeRequestInput,
    title: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ForgeCommentActionPayload {
    idempotency_key: String,
    input: vibex_core::PostCommentInput,
    title: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ForgeCleanupActionPayload {
    repo_full_name: String,
    input: vibex_core::MergeCleanupDecisionInput,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ForgeDenyActionPayload {
    label: String,
}

const FORGE_CARD_DEDUP_CAPACITY: usize = 1024;

/// Bounded FIFO deduplication ring for outbound Forge IM cards.
///
/// Evicts only the single oldest key once capacity is reached rather than
/// clearing all entries at once, so recent Forge card keys remain deduplicated
/// across the capacity boundary.
pub(super) struct BoundedDedupRing {
    entries: std::collections::HashSet<String>,
    order: std::collections::VecDeque<String>,
    capacity: usize,
}

impl BoundedDedupRing {
    pub(super) fn new(capacity: usize) -> Self {
        Self {
            entries: std::collections::HashSet::with_capacity(
                capacity.min(FORGE_CARD_DEDUP_CAPACITY),
            ),
            order: std::collections::VecDeque::with_capacity(
                capacity.min(FORGE_CARD_DEDUP_CAPACITY),
            ),
            capacity,
        }
    }

    pub(super) fn insert(&mut self, key: String) -> bool {
        if self.capacity == 0 {
            return true;
        }
        if self.entries.contains(&key) {
            return false;
        }
        while self.entries.len() >= self.capacity {
            if let Some(oldest) = self.order.pop_front() {
                self.entries.remove(&oldest);
            } else {
                break;
            }
        }
        self.order.push_back(key.clone());
        self.entries.insert(key)
    }
}

impl Default for BoundedDedupRing {
    fn default() -> Self {
        Self::new(FORGE_CARD_DEDUP_CAPACITY)
    }
}

impl ImChannelService {
    /// Atomically claims delivery of a Forge IM card for `(binding_id, dedup_key)`
    /// so repeated `record_offer` updates never spam duplicate cards.
    pub(super) fn claim_forge_card_delivery(
        &self,
        binding_id: &ImBindingId,
        dedup_key: &str,
    ) -> bool {
        let key = format!("{}:{dedup_key}", binding_id.as_str());
        let mut guard = self
            .inner
            .sent_forge_cards
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.insert(key)
    }

    /// Sends an interactive Forge PR merge approval card (pinned to `expected_head_sha`)
    /// to every active IM binding for `session_id` (§7.3).
    pub async fn send_forge_pr_merge_approval_card(
        &self,
        session_id: &VibexSessionId,
        idempotency_key: &str,
        input: &vibex_core::MergeChangeRequestInput,
        pr_title: &str,
    ) -> VibexResult<usize> {
        let conn = self.open()?;
        let bindings = ImBindingRepository::list_active_for_session(&conn, session_id)?;
        let mut delivered = 0usize;
        let now = unix_timestamp_ms();
        let approve_payload = serde_json::to_string(&ForgeMergeActionPayload {
            idempotency_key: idempotency_key.to_string(),
            input: input.clone(),
            title: pr_title.to_string(),
        })
        .map_err(|_| {
            VibexError::validation(
                "im_forge_payload_invalid",
                "forge merge approval payload could not be encoded",
            )
        })?;
        let deny_payload = serde_json::to_string(&ForgeDenyActionPayload {
            label: format!("{} #{}", input.repo.full_name(), input.pr_number),
        })
        .map_err(|_| {
            VibexError::validation(
                "im_forge_payload_invalid",
                "forge deny payload could not be encoded",
            )
        })?;

        for binding in bindings {
            if !self.claim_forge_card_delivery(&binding.binding_id, idempotency_key) {
                continue;
            }
            let Some(runtime) = self
                .inner
                .channels
                .read()
                .await
                .get(&binding.channel_id)
                .cloned()
            else {
                continue;
            };
            let card_id = format!("imforge_{}", Uuid::new_v4().simple());
            let locale = self.locale_for_channel(&binding.channel_id);
            let approve_id = ImActionId::new();
            let approve_code = action_short_code(&approve_id);
            let deny_id = ImActionId::new();
            let deny_code = action_short_code(&deny_id);

            ImActionRepository::insert(
                &conn,
                &ImActionRecord {
                    action_id: approve_id.clone(),
                    short_code: approve_code.clone(),
                    card_id: Some(card_id.clone()),
                    channel_id: binding.channel_id.clone(),
                    binding_id: binding.binding_id.clone(),
                    kind: ACTION_FORGE_MERGE_APPROVE.to_string(),
                    payload_json: approve_payload.clone(),
                    expires_at_ms: now.saturating_add(PAIRING_TTL_MS),
                    consumed_at_ms: None,
                    consumed_by_principal_id: None,
                    created_at_ms: now,
                },
            )?;
            ImActionRepository::insert(
                &conn,
                &ImActionRecord {
                    action_id: deny_id.clone(),
                    short_code: deny_code.clone(),
                    card_id: Some(card_id.clone()),
                    channel_id: binding.channel_id.clone(),
                    binding_id: binding.binding_id.clone(),
                    kind: ACTION_FORGE_DENY.to_string(),
                    payload_json: deny_payload.clone(),
                    expires_at_ms: now.saturating_add(PAIRING_TTL_MS),
                    consumed_at_ms: None,
                    consumed_by_principal_id: None,
                    created_at_ms: now,
                },
            )?;

            let approve_label = locale.text("Approve Merge", "批准合并", "批准合併");
            let deny_label = locale.text("Cancel", "取消", "取消");
            let mut text = render::forge_pr_merge_approval_card(
                locale,
                &input.repo.full_name(),
                input.pr_number,
                pr_title,
                &input.expected_head_sha,
                input.method,
            );
            text.push_str(&format!(
                "\n{approve_label}: {approve_code} · {deny_label}: {deny_code}"
            ));
            let buttons = vec![
                ImButton {
                    action_id: approve_id,
                    label: format!("{approve_label} ({approve_code})"),
                },
                ImButton {
                    action_id: deny_id,
                    label: format!("{deny_label} ({deny_code})"),
                },
            ];
            let target = ImTarget {
                chat_id: binding.external_chat_id.clone(),
                thread_key: binding.thread_key.clone(),
            };
            if runtime
                .outbox
                .send(target, text, buttons, false, OutboundPriority::Critical)
                .await
                .is_ok()
            {
                delivered += 1;
            }
        }
        Ok(delivered)
    }

    /// Sends an interactive Forge issue/PR comment approval card to every active IM
    /// binding for `session_id` (§7.3).
    pub async fn send_forge_issue_comment_approval_card(
        &self,
        session_id: &VibexSessionId,
        idempotency_key: &str,
        input: &vibex_core::PostCommentInput,
        title: &str,
    ) -> VibexResult<usize> {
        let conn = self.open()?;
        let bindings = ImBindingRepository::list_active_for_session(&conn, session_id)?;
        let mut delivered = 0usize;
        let now = unix_timestamp_ms();
        let approve_payload = serde_json::to_string(&ForgeCommentActionPayload {
            idempotency_key: idempotency_key.to_string(),
            input: input.clone(),
            title: title.to_string(),
        })
        .map_err(|_| {
            VibexError::validation(
                "im_forge_payload_invalid",
                "forge comment approval payload could not be encoded",
            )
        })?;
        let deny_payload = serde_json::to_string(&ForgeDenyActionPayload {
            label: format!("{} #{}", input.repo.full_name(), input.entity_number),
        })
        .map_err(|_| {
            VibexError::validation(
                "im_forge_payload_invalid",
                "forge deny payload could not be encoded",
            )
        })?;

        for binding in bindings {
            if !self.claim_forge_card_delivery(&binding.binding_id, idempotency_key) {
                continue;
            }
            let Some(runtime) = self
                .inner
                .channels
                .read()
                .await
                .get(&binding.channel_id)
                .cloned()
            else {
                continue;
            };
            let card_id = format!("imforge_{}", Uuid::new_v4().simple());
            let locale = self.locale_for_channel(&binding.channel_id);
            let approve_id = ImActionId::new();
            let approve_code = action_short_code(&approve_id);
            let deny_id = ImActionId::new();
            let deny_code = action_short_code(&deny_id);

            ImActionRepository::insert(
                &conn,
                &ImActionRecord {
                    action_id: approve_id.clone(),
                    short_code: approve_code.clone(),
                    card_id: Some(card_id.clone()),
                    channel_id: binding.channel_id.clone(),
                    binding_id: binding.binding_id.clone(),
                    kind: ACTION_FORGE_COMMENT_APPROVE.to_string(),
                    payload_json: approve_payload.clone(),
                    expires_at_ms: now.saturating_add(PAIRING_TTL_MS),
                    consumed_at_ms: None,
                    consumed_by_principal_id: None,
                    created_at_ms: now,
                },
            )?;
            ImActionRepository::insert(
                &conn,
                &ImActionRecord {
                    action_id: deny_id.clone(),
                    short_code: deny_code.clone(),
                    card_id: Some(card_id.clone()),
                    channel_id: binding.channel_id.clone(),
                    binding_id: binding.binding_id.clone(),
                    kind: ACTION_FORGE_DENY.to_string(),
                    payload_json: deny_payload.clone(),
                    expires_at_ms: now.saturating_add(PAIRING_TTL_MS),
                    consumed_at_ms: None,
                    consumed_by_principal_id: None,
                    created_at_ms: now,
                },
            )?;

            let approve_label = locale.text("Post Comment", "发送评论", "發送評論");
            let deny_label = locale.text("Cancel", "取消", "取消");
            let mut text = render::forge_issue_comment_approval_card(
                locale,
                &input.repo.full_name(),
                input.entity_number,
                title,
                &input.body,
            );
            text.push_str(&format!(
                "\n{approve_label}: {approve_code} · {deny_label}: {deny_code}"
            ));
            let buttons = vec![
                ImButton {
                    action_id: approve_id,
                    label: format!("{approve_label} ({approve_code})"),
                },
                ImButton {
                    action_id: deny_id,
                    label: format!("{deny_label} ({deny_code})"),
                },
            ];
            let target = ImTarget {
                chat_id: binding.external_chat_id.clone(),
                thread_key: binding.thread_key.clone(),
            };
            if runtime
                .outbox
                .send(target, text, buttons, false, OutboundPriority::Critical)
                .await
                .is_ok()
            {
                delivered += 1;
            }
        }
        Ok(delivered)
    }

    /// Sends an interactive post-merge worktree cleanup offer card (`Clean Up` / `Keep`)
    /// to every active IM binding for `session_id` (§7.3).
    pub async fn send_forge_cleanup_offer_card(
        &self,
        session_id: &VibexSessionId,
        idempotency_key: &str,
        repo_full_name: &str,
        repo_key: &str,
        pr_number: u64,
        worktree_path: &str,
    ) -> VibexResult<usize> {
        let conn = self.open()?;
        let bindings = ImBindingRepository::list_active_for_session(&conn, session_id)?;
        let mut delivered = 0usize;
        let now = unix_timestamp_ms();
        let clean_payload = serde_json::to_string(&ForgeCleanupActionPayload {
            repo_full_name: repo_full_name.to_string(),
            input: vibex_core::MergeCleanupDecisionInput {
                repo_key: repo_key.to_string(),
                pr_number,
                worktree_path: worktree_path.to_string(),
                decision: vibex_core::MergeCleanupStatus::Cleaned,
                client_id: Some("im_channel".to_string()),
            },
        })
        .map_err(|_| {
            VibexError::validation(
                "im_forge_payload_invalid",
                "forge cleanup payload could not be encoded",
            )
        })?;
        let keep_payload = serde_json::to_string(&ForgeCleanupActionPayload {
            repo_full_name: repo_full_name.to_string(),
            input: vibex_core::MergeCleanupDecisionInput {
                repo_key: repo_key.to_string(),
                pr_number,
                worktree_path: worktree_path.to_string(),
                decision: vibex_core::MergeCleanupStatus::Kept,
                client_id: Some("im_channel".to_string()),
            },
        })
        .map_err(|_| {
            VibexError::validation(
                "im_forge_payload_invalid",
                "forge keep payload could not be encoded",
            )
        })?;

        for binding in bindings {
            if !self.claim_forge_card_delivery(&binding.binding_id, idempotency_key) {
                continue;
            }
            let Some(runtime) = self
                .inner
                .channels
                .read()
                .await
                .get(&binding.channel_id)
                .cloned()
            else {
                continue;
            };
            let card_id = format!("imforge_{}", Uuid::new_v4().simple());
            let locale = self.locale_for_channel(&binding.channel_id);
            let clean_id = ImActionId::new();
            let clean_code = action_short_code(&clean_id);
            let keep_id = ImActionId::new();
            let keep_code = action_short_code(&keep_id);

            ImActionRepository::insert(
                &conn,
                &ImActionRecord {
                    action_id: clean_id.clone(),
                    short_code: clean_code.clone(),
                    card_id: Some(card_id.clone()),
                    channel_id: binding.channel_id.clone(),
                    binding_id: binding.binding_id.clone(),
                    kind: ACTION_FORGE_CLEANUP_APPROVE.to_string(),
                    payload_json: clean_payload.clone(),
                    expires_at_ms: now.saturating_add(PAIRING_TTL_MS * 6),
                    consumed_at_ms: None,
                    consumed_by_principal_id: None,
                    created_at_ms: now,
                },
            )?;
            ImActionRepository::insert(
                &conn,
                &ImActionRecord {
                    action_id: keep_id.clone(),
                    short_code: keep_code.clone(),
                    card_id: Some(card_id.clone()),
                    channel_id: binding.channel_id.clone(),
                    binding_id: binding.binding_id.clone(),
                    kind: ACTION_FORGE_CLEANUP_KEEP.to_string(),
                    payload_json: keep_payload.clone(),
                    expires_at_ms: now.saturating_add(PAIRING_TTL_MS * 6),
                    consumed_at_ms: None,
                    consumed_by_principal_id: None,
                    created_at_ms: now,
                },
            )?;

            let clean_label = locale.text("Clean Up Worktree", "清理工作树", "清理工作樹");
            let keep_label = locale.text("Keep Worktree", "保留工作树", "保留工作樹");
            let mut text =
                render::forge_cleanup_offer_card(locale, repo_full_name, pr_number, worktree_path);
            text.push_str(&format!(
                "\n{clean_label}: {clean_code} · {keep_label}: {keep_code}"
            ));
            let buttons = vec![
                ImButton {
                    action_id: clean_id,
                    label: format!("{clean_label} ({clean_code})"),
                },
                ImButton {
                    action_id: keep_id,
                    label: format!("{keep_label} ({keep_code})"),
                },
            ];
            let target = ImTarget {
                chat_id: binding.external_chat_id.clone(),
                thread_key: binding.thread_key.clone(),
            };
            if runtime
                .outbox
                .send(target, text, buttons, false, OutboundPriority::Normal)
                .await
                .is_ok()
            {
                delivered += 1;
            }
        }
        Ok(delivered)
    }

    /// Sends a concise Forge CI / PR watch notice to every active IM binding for `session_id` (§7.3).
    pub async fn send_forge_ci_watch_notice(
        &self,
        session_id: &VibexSessionId,
        repo_full_name: &str,
        pr_number: u64,
        title: &str,
        summary: &str,
    ) -> VibexResult<usize> {
        let conn = self.open()?;
        let bindings = ImBindingRepository::list_active_for_session(&conn, session_id)?;
        let mut delivered = 0usize;
        for binding in bindings {
            let Some(runtime) = self
                .inner
                .channels
                .read()
                .await
                .get(&binding.channel_id)
                .cloned()
            else {
                continue;
            };
            let locale = self.locale_for_channel(&binding.channel_id);
            let text =
                render::forge_ci_watch_notice(locale, repo_full_name, pr_number, title, summary);
            let target = ImTarget {
                chat_id: binding.external_chat_id.clone(),
                thread_key: binding.thread_key.clone(),
            };
            if runtime
                .outbox
                .send(target, text, Vec::new(), false, OutboundPriority::Normal)
                .await
                .is_ok()
            {
                delivered += 1;
            }
        }
        Ok(delivered)
    }

    /// Sends a concise Forge issue watch / NeedsYou notice to every active IM binding for `session_id` (§7.3).
    pub async fn send_forge_issue_watch_notice(
        &self,
        session_id: &VibexSessionId,
        repo_full_name: &str,
        issue_number: u64,
        title: &str,
        summary: &str,
    ) -> VibexResult<usize> {
        let conn = self.open()?;
        let bindings = ImBindingRepository::list_active_for_session(&conn, session_id)?;
        let mut delivered = 0usize;
        for binding in bindings {
            let Some(runtime) = self
                .inner
                .channels
                .read()
                .await
                .get(&binding.channel_id)
                .cloned()
            else {
                continue;
            };
            let locale = self.locale_for_channel(&binding.channel_id);
            let text = render::forge_issue_watch_notice(
                locale,
                repo_full_name,
                issue_number,
                title,
                summary,
            );
            let target = ImTarget {
                chat_id: binding.external_chat_id.clone(),
                thread_key: binding.thread_key.clone(),
            };
            if runtime
                .outbox
                .send(target, text, Vec::new(), false, OutboundPriority::Normal)
                .await
                .is_ok()
            {
                delivered += 1;
            }
        }
        Ok(delivered)
    }

    /// Sends a concise Cloud Assistant proactive update or confirmation notice
    /// to every active IM binding attached to `session_id`.
    pub async fn send_cloud_assistant_notice(
        &self,
        session_id: &VibexSessionId,
        heading: &str,
        body: &str,
    ) -> VibexResult<usize> {
        let conn = self.open()?;
        let bindings = ImBindingRepository::list_active_for_session(&conn, session_id)?;
        let mut delivered = 0usize;
        let text = if body.trim().is_empty() {
            heading.trim().to_string()
        } else {
            format!("{}\n\n{}", heading.trim(), body.trim())
        };
        for binding in bindings {
            let Some(runtime) = self
                .inner
                .channels
                .read()
                .await
                .get(&binding.channel_id)
                .cloned()
            else {
                continue;
            };
            let target = ImTarget {
                chat_id: binding.external_chat_id.clone(),
                thread_key: binding.thread_key.clone(),
            };
            if runtime
                .outbox
                .send(
                    target,
                    text.clone(),
                    Vec::new(),
                    false,
                    OutboundPriority::Normal,
                )
                .await
                .is_ok()
            {
                delivered += 1;
            }
        }
        Ok(delivered)
    }

    /// Sends an interactive Cloud Assistant approval card (`Allow once` / `Deny`)
    /// to every active IM binding for `session_id`, honoring `once_only` by
    /// stripping persistent `AllowAlways` / `RejectAlways` options.
    pub async fn send_cloud_assistant_approval_card(
        &self,
        session_id: &VibexSessionId,
        bot_name: &str,
        ticket: &vibex_core::CloudAssistantApprovalTicket,
    ) -> VibexResult<usize> {
        let narrowed_options: Vec<&vibex_core::CloudAssistantApprovalOption> = ticket
            .options
            .iter()
            .filter(|opt| !ticket.once_only || opt.kind.is_single_use())
            .collect();
        if narrowed_options.is_empty() {
            return self
                .send_cloud_assistant_notice(
                    session_id,
                    &format!("{bot_name} · Action needs confirmation"),
                    &ticket.title,
                )
                .await;
        }

        let conn = self.open()?;
        let bindings = ImBindingRepository::list_active_for_session(&conn, session_id)?;
        let mut delivered = 0usize;
        let now = unix_timestamp_ms();
        let dedup_key = format!("ca_approval:{}", ticket.ticket_id);

        for binding in bindings {
            if !self.claim_forge_card_delivery(&binding.binding_id, &dedup_key) {
                continue;
            }
            let Some(runtime) = self
                .inner
                .channels
                .read()
                .await
                .get(&binding.channel_id)
                .cloned()
            else {
                continue;
            };
            let card_id = format!("imca_{}", Uuid::new_v4().simple());
            let locale = self.locale_for_channel(&binding.channel_id);
            let mut buttons = Vec::with_capacity(narrowed_options.len());
            let mut code_hints = Vec::with_capacity(narrowed_options.len());

            for opt in &narrowed_options {
                let label = opt
                    .label
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .map(ToString::to_string)
                    .unwrap_or_else(|| match opt.kind {
                        vibex_core::CloudAssistantApprovalOptionKind::AllowOnce => locale
                            .text("Allow once", "允许本次", "允許本次")
                            .to_string(),
                        vibex_core::CloudAssistantApprovalOptionKind::AllowAlways => locale
                            .text("Always allow", "始终允许", "始終允許")
                            .to_string(),
                        vibex_core::CloudAssistantApprovalOptionKind::RejectOnce
                        | vibex_core::CloudAssistantApprovalOptionKind::RejectAlways => {
                            locale.text("Deny", "拒绝", "拒絕").to_string()
                        }
                    });
                let action_id = ImActionId::new();
                let short_code = action_short_code(&action_id);
                let payload_json = serde_json::to_string(&CloudApprovalActionPayload {
                    ticket_id: ticket.ticket_id.clone(),
                    option_id: opt.id.clone(),
                    label: label.clone(),
                })
                .map_err(|_| {
                    VibexError::validation(
                        "im_cloud_approval_payload_invalid",
                        "failed to encode cloud approval action payload",
                    )
                })?;
                ImActionRepository::insert(
                    &conn,
                    &ImActionRecord {
                        action_id: action_id.clone(),
                        short_code: short_code.clone(),
                        card_id: Some(card_id.clone()),
                        channel_id: binding.channel_id.clone(),
                        binding_id: binding.binding_id.clone(),
                        kind: ACTION_CLOUD_APPROVAL_DECIDE.to_string(),
                        payload_json,
                        expires_at_ms: now.saturating_add(PAIRING_TTL_MS),
                        consumed_at_ms: None,
                        consumed_by_principal_id: None,
                        created_at_ms: now,
                    },
                )?;
                code_hints.push(format!("{label}: {short_code}"));
                buttons.push(ImButton {
                    action_id,
                    label: format!("{label} ({short_code})"),
                });
            }

            let context_line = if ticket.once_only {
                match locale {
                    ImLocale::En => {
                        format!("From {bot_name} · Acts on your external account · Single-use only")
                    }
                    ImLocale::ZhCn => {
                        format!("来自 {bot_name} · 将在外部账号中执行 · 仅限本次生效")
                    }
                    ImLocale::ZhTw => {
                        format!("來自 {bot_name} · 將在外部帳號中執行 · 僅限本次生效")
                    }
                }
            } else {
                match locale {
                    ImLocale::En => format!("From {bot_name} · Acts on your external account"),
                    ImLocale::ZhCn => format!("来自 {bot_name} · 将在外部账号中执行"),
                    ImLocale::ZhTw => format!("來自 {bot_name} · 將在外部帳號中執行"),
                }
            };
            let mut text = format!("{context_line}\n\n{}", ticket.title.trim());
            if !ticket.detail.trim().is_empty() {
                let preview: String = ticket.detail.trim().chars().take(600).collect();
                text.push_str(&format!("\n{preview}"));
            }
            text.push_str(&format!("\n\n{}", code_hints.join(" · ")));

            let target = ImTarget {
                chat_id: binding.external_chat_id.clone(),
                thread_key: binding.thread_key.clone(),
            };
            if runtime
                .outbox
                .send(target, text, buttons, false, OutboundPriority::Critical)
                .await
                .is_ok()
            {
                delivered += 1;
            }
        }
        Ok(delivered)
    }

    /// Sends an interactive Cloud Assistant outbound handoff consent card
    /// (`Send to <Cloud>` / `Decline`) to active IM bindings for `session_id`.
    pub async fn send_cloud_assistant_handoff_consent_card(
        &self,
        session_id: &VibexSessionId,
        target_bot_name: &str,
        handoff: &vibex_core::CloudAssistantHandoffRecord,
    ) -> VibexResult<usize> {
        let conn = self.open()?;
        let bindings = ImBindingRepository::list_active_for_session(&conn, session_id)?;
        let mut delivered = 0usize;
        let now = unix_timestamp_ms();
        let dedup_key = format!("ca_handoff:{}", handoff.handoff_id);

        for binding in bindings {
            if !self.claim_forge_card_delivery(&binding.binding_id, &dedup_key) {
                continue;
            }
            let Some(runtime) = self
                .inner
                .channels
                .read()
                .await
                .get(&binding.channel_id)
                .cloned()
            else {
                continue;
            };
            let card_id = format!("imcah_{}", Uuid::new_v4().simple());
            let locale = self.locale_for_channel(&binding.channel_id);
            let send_id = ImActionId::new();
            let send_code = action_short_code(&send_id);
            let decline_id = ImActionId::new();
            let decline_code = action_short_code(&decline_id);

            let send_payload = serde_json::to_string(&CloudHandoffConsentActionPayload {
                handoff_id: handoff.handoff_id.clone(),
                decision: vibex_core::CloudAssistantHandoffConsentDecision::SendOnce,
                target_bot_name: target_bot_name.to_string(),
                title: handoff.title.clone(),
            })
            .map_err(|_| {
                VibexError::validation(
                    "im_cloud_handoff_payload_invalid",
                    "failed to encode cloud handoff consent payload",
                )
            })?;
            let decline_payload = serde_json::to_string(&CloudHandoffConsentActionPayload {
                handoff_id: handoff.handoff_id.clone(),
                decision: vibex_core::CloudAssistantHandoffConsentDecision::Decline,
                target_bot_name: target_bot_name.to_string(),
                title: handoff.title.clone(),
            })
            .map_err(|_| {
                VibexError::validation(
                    "im_cloud_handoff_payload_invalid",
                    "failed to encode cloud handoff decline payload",
                )
            })?;

            ImActionRepository::insert(
                &conn,
                &ImActionRecord {
                    action_id: send_id.clone(),
                    short_code: send_code.clone(),
                    card_id: Some(card_id.clone()),
                    channel_id: binding.channel_id.clone(),
                    binding_id: binding.binding_id.clone(),
                    kind: ACTION_CLOUD_HANDOFF_CONSENT.to_string(),
                    payload_json: send_payload,
                    expires_at_ms: now.saturating_add(PAIRING_TTL_MS),
                    consumed_at_ms: None,
                    consumed_by_principal_id: None,
                    created_at_ms: now,
                },
            )?;
            ImActionRepository::insert(
                &conn,
                &ImActionRecord {
                    action_id: decline_id.clone(),
                    short_code: decline_code.clone(),
                    card_id: Some(card_id.clone()),
                    channel_id: binding.channel_id.clone(),
                    binding_id: binding.binding_id.clone(),
                    kind: ACTION_CLOUD_HANDOFF_CONSENT.to_string(),
                    payload_json: decline_payload,
                    expires_at_ms: now.saturating_add(PAIRING_TTL_MS),
                    consumed_at_ms: None,
                    consumed_by_principal_id: None,
                    created_at_ms: now,
                },
            )?;

            let send_label = match locale {
                ImLocale::En => format!("Send to {target_bot_name}"),
                ImLocale::ZhCn => format!("发给 {target_bot_name}"),
                ImLocale::ZhTw => format!("傳送給 {target_bot_name}"),
            };
            let decline_label = locale.text("Decline", "取消委派", "取消委派");
            let header = match locale {
                ImLocale::En => {
                    format!("Will send to {target_bot_name} (external cloud service)")
                }
                ImLocale::ZhCn => format!("将发给 {target_bot_name}（外部云端服务）"),
                ImLocale::ZhTw => format!("將傳送給 {target_bot_name}（外部雲端服務）"),
            };
            let mut text = format!("{header}\n{}", handoff.title.trim());
            if handoff.redaction_warning {
                text.push('\n');
                text.push_str(locale.text(
                    "Warning: potential secret detected and masked. Review carefully before sending.",
                    "警告：检测到疑似密钥或令牌，已自动遮蔽，请核对后再发送。",
                    "警告：偵測到疑似金鑰或權杖，已自動遮蔽，請核對後再傳送。",
                ));
            }
            let preview: String = handoff.outbound_prompt.trim().chars().take(500).collect();
            if !preview.is_empty() {
                text.push_str(&format!("\n\n{preview}"));
            }
            text.push_str(&format!(
                "\n\n{send_label}: {send_code} · {decline_label}: {decline_code}"
            ));
            let buttons = vec![
                ImButton {
                    action_id: send_id,
                    label: format!("{send_label} ({send_code})"),
                },
                ImButton {
                    action_id: decline_id,
                    label: format!("{decline_label} ({decline_code})"),
                },
            ];
            let target = ImTarget {
                chat_id: binding.external_chat_id.clone(),
                thread_key: binding.thread_key.clone(),
            };
            if runtime
                .outbox
                .send(target, text, buttons, false, OutboundPriority::Critical)
                .await
                .is_ok()
            {
                delivered += 1;
            }
        }
        Ok(delivered)
    }

    /// Handles interactive Cloud Assistant approval & handoff consent buttons
    /// atomically against the authoritative Cloud Assistant runtime.
    pub(super) async fn handle_cloud_assistant_action(
        &self,
        event: &ImInboundEvent,
        runtime: &ChannelRuntime,
        principal: &ImPrincipalRecord,
        action: &ImActionRecord,
    ) -> VibexResult<bool> {
        let kind = action.kind.as_str();
        if !matches!(
            kind,
            ACTION_CLOUD_APPROVAL_DECIDE | ACTION_CLOUD_HANDOFF_CONSENT
        ) {
            return Ok(false);
        }
        let locale = self.locale(event);
        let conn = self.open()?;
        let now = unix_timestamp_ms();
        if !ImActionRepository::consume(&conn, &action.action_id, &principal.principal_id, now)? {
            self.reply(
                event,
                runtime,
                locale.text(
                    "That Cloud Assistant request was already handled.",
                    "该云端助手确认请求已处理。",
                    "該雲端助手確認請求已處理。",
                ),
            )
            .await?;
            return Ok(true);
        }
        if let Some(card_id) = action.card_id.as_deref() {
            let _ = ImActionRepository::invalidate_for_card(&conn, card_id, now);
        }

        match kind {
            ACTION_CLOUD_APPROVAL_DECIDE => {
                let payload: CloudApprovalActionPayload =
                    serde_json::from_str(&action.payload_json).map_err(|_| {
                        VibexError::validation(
                            "im_action_payload_invalid",
                            "cloud approval action payload is invalid",
                        )
                    })?;
                match self
                    .inner
                    .agent
                    .resolve_cloud_assistant_approval(
                        vibex_core::CloudAssistantResolveApprovalRequest {
                            ticket_id: payload.ticket_id,
                            option_id: payload.option_id,
                        },
                    )
                    .await
                {
                    Ok(_) => {
                        let msg = match locale {
                            ImLocale::En => format!("Submitted decision: {}", payload.label),
                            ImLocale::ZhCn => format!("已提交确认结果：{}", payload.label),
                            ImLocale::ZhTw => format!("已提交確認結果：{}", payload.label),
                        };
                        self.reply(event, runtime, &msg).await?;
                    }
                    Err(err) => {
                        let msg = match locale {
                            ImLocale::En => {
                                format!("Could not resolve cloud approval: {}", err.message)
                            }
                            ImLocale::ZhCn => format!("无法提交云端审批：{}", err.message),
                            ImLocale::ZhTw => format!("無法提交雲端審批：{}", err.message),
                        };
                        self.reply(event, runtime, &msg).await?;
                    }
                }
            }
            ACTION_CLOUD_HANDOFF_CONSENT => {
                let payload: CloudHandoffConsentActionPayload =
                    serde_json::from_str(&action.payload_json).map_err(|_| {
                        VibexError::validation(
                            "im_action_payload_invalid",
                            "cloud handoff consent payload is invalid",
                        )
                    })?;
                let declined =
                    payload.decision == vibex_core::CloudAssistantHandoffConsentDecision::Decline;
                match self
                    .inner
                    .agent
                    .resolve_cloud_assistant_handoff_consent(
                        vibex_core::CloudAssistantResolveHandoffConsentRequest {
                            handoff_id: payload.handoff_id,
                            decision: payload.decision,
                            edited_prompt: None,
                        },
                    )
                    .await
                {
                    Ok(_) => {
                        let msg = if declined {
                            match locale {
                                ImLocale::En => format!("Declined handoff: {}", payload.title),
                                ImLocale::ZhCn => format!("已取消委派：{}", payload.title),
                                ImLocale::ZhTw => format!("已取消委派：{}", payload.title),
                            }
                        } else {
                            match locale {
                                ImLocale::En => format!(
                                    "Sent handoff to {}: {}",
                                    payload.target_bot_name, payload.title
                                ),
                                ImLocale::ZhCn => {
                                    format!("已发给 {}：{}", payload.target_bot_name, payload.title)
                                }
                                ImLocale::ZhTw => format!(
                                    "已傳送給 {}：{}",
                                    payload.target_bot_name, payload.title
                                ),
                            }
                        };
                        self.reply(event, runtime, &msg).await?;
                    }
                    Err(err) => {
                        let msg = match locale {
                            ImLocale::En => {
                                format!("Could not resolve cloud handoff: {}", err.message)
                            }
                            ImLocale::ZhCn => format!("无法处理云端委派：{}", err.message),
                            ImLocale::ZhTw => format!("無法處理雲端委派：{}", err.message),
                        };
                        self.reply(event, runtime, &msg).await?;
                    }
                }
            }
            _ => {}
        }
        Ok(true)
    }

    /// Handles interactive Forge approval buttons (`forge:merge:approve`,
    /// `forge:comment:approve`, `forge:cleanup:approve`, `forge:cleanup:keep`,
    /// `forge:deny`) atomically through the Forge action ledger / cleanup offer store.
    pub(super) async fn handle_forge_action(
        &self,
        event: &ImInboundEvent,
        runtime: &ChannelRuntime,
        principal: &ImPrincipalRecord,
        action: &ImActionRecord,
    ) -> VibexResult<bool> {
        let kind = action.kind.as_str();
        if !matches!(
            kind,
            ACTION_FORGE_MERGE_APPROVE
                | ACTION_FORGE_COMMENT_APPROVE
                | ACTION_FORGE_CLEANUP_APPROVE
                | ACTION_FORGE_CLEANUP_KEEP
                | ACTION_FORGE_DENY
        ) {
            return Ok(false);
        }
        let locale = self.locale(event);
        let conn = self.open()?;
        let now = unix_timestamp_ms();
        if !ImActionRepository::consume(&conn, &action.action_id, &principal.principal_id, now)? {
            self.reply(
                event,
                runtime,
                locale.text(
                    "That Repo Hub action was already handled.",
                    "这个仓库中心操作已经处理过了。",
                    "這個倉庫中心操作已經處理過了。",
                ),
            )
            .await?;
            return Ok(true);
        }
        if let Some(card_id) = action.card_id.as_deref() {
            let _ = ImActionRepository::invalidate_for_card(&conn, card_id, now);
        }

        match kind {
            ACTION_FORGE_MERGE_APPROVE => {
                let payload: ForgeMergeActionPayload = serde_json::from_str(&action.payload_json)
                    .map_err(|_| {
                    VibexError::validation(
                        "im_action_payload_invalid",
                        "forge merge action payload is invalid",
                    )
                })?;
                let repo_name = payload.input.repo.full_name();
                let pr_number = payload.input.pr_number;
                let short_sha: String = payload.input.expected_head_sha.chars().take(7).collect();
                match self
                    .inner
                    .agent
                    .execute_forge_merge(&payload.idempotency_key, payload.input)
                    .await
                {
                    Ok(receipt) => {
                        let detail = receipt.message.as_deref().unwrap_or("committed");
                        let msg = match locale {
                            ImLocale::En => format!(
                                "✅ Merged {repo_name} #{pr_number} ({short_sha}) · {detail}"
                            ),
                            ImLocale::ZhCn => format!(
                                "✅ 已合并 {repo_name} #{pr_number} ({short_sha}) · {detail}"
                            ),
                            ImLocale::ZhTw => format!(
                                "✅ 已合併 {repo_name} #{pr_number} ({short_sha}) · {detail}"
                            ),
                        };
                        self.reply(event, runtime, &msg).await?;
                    }
                    Err(err) => {
                        let msg = match locale {
                            ImLocale::En => {
                                format!(
                                    "❌ Merge failed for {repo_name} #{pr_number}: {}",
                                    err.message
                                )
                            }
                            ImLocale::ZhCn => {
                                format!("❌ 合并 {repo_name} #{pr_number} 失败：{}", err.message)
                            }
                            ImLocale::ZhTw => {
                                format!("❌ 合併 {repo_name} #{pr_number} 失敗：{}", err.message)
                            }
                        };
                        self.reply(event, runtime, &msg).await?;
                    }
                }
            }
            ACTION_FORGE_COMMENT_APPROVE => {
                let payload: ForgeCommentActionPayload = serde_json::from_str(&action.payload_json)
                    .map_err(|_| {
                        VibexError::validation(
                            "im_action_payload_invalid",
                            "forge comment action payload is invalid",
                        )
                    })?;
                let repo_name = payload.input.repo.full_name();
                let num = payload.input.entity_number;
                match self
                    .inner
                    .agent
                    .execute_forge_comment(&payload.idempotency_key, payload.input)
                    .await
                {
                    Ok(receipt) => {
                        let detail = receipt.message.as_deref().unwrap_or("committed");
                        let msg = match locale {
                            ImLocale::En => {
                                format!("✅ Posted comment on {repo_name} #{num} · {detail}")
                            }
                            ImLocale::ZhCn => {
                                format!("✅ 已在 {repo_name} #{num} 发布评论 · {detail}")
                            }
                            ImLocale::ZhTw => {
                                format!("✅ 已在 {repo_name} #{num} 發佈評論 · {detail}")
                            }
                        };
                        self.reply(event, runtime, &msg).await?;
                    }
                    Err(err) => {
                        let msg = match locale {
                            ImLocale::En => {
                                format!("❌ Comment failed on {repo_name} #{num}: {}", err.message)
                            }
                            ImLocale::ZhCn => {
                                format!("❌ 在 {repo_name} #{num} 发布评论失败：{}", err.message)
                            }
                            ImLocale::ZhTw => {
                                format!("❌ 在 {repo_name} #{num} 發佈評論失敗：{}", err.message)
                            }
                        };
                        self.reply(event, runtime, &msg).await?;
                    }
                }
            }
            ACTION_FORGE_CLEANUP_APPROVE | ACTION_FORGE_CLEANUP_KEEP => {
                let payload: ForgeCleanupActionPayload = serde_json::from_str(&action.payload_json)
                    .map_err(|_| {
                        VibexError::validation(
                            "im_action_payload_invalid",
                            "forge cleanup action payload is invalid",
                        )
                    })?;
                let repo_name = payload.repo_full_name;
                let pr_number = payload.input.pr_number;
                let cleaned = kind == ACTION_FORGE_CLEANUP_APPROVE;
                match self
                    .inner
                    .agent
                    .execute_forge_cleanup_decision(payload.input)
                    .await
                {
                    Ok(_) => {
                        let msg = if cleaned {
                            match locale {
                                ImLocale::En => {
                                    format!("🧹 Cleaned up worktree for {repo_name} #{pr_number}.")
                                }
                                ImLocale::ZhCn => {
                                    format!("🧹 已清理 {repo_name} #{pr_number} 的工作树。")
                                }
                                ImLocale::ZhTw => {
                                    format!("🧹 已清理 {repo_name} #{pr_number} 的工作樹。")
                                }
                            }
                        } else {
                            match locale {
                                ImLocale::En => {
                                    format!("📁 Kept worktree for {repo_name} #{pr_number}.")
                                }
                                ImLocale::ZhCn => {
                                    format!("📁 已保留 {repo_name} #{pr_number} 的工作树。")
                                }
                                ImLocale::ZhTw => {
                                    format!("📁 已保留 {repo_name} #{pr_number} 的工作樹。")
                                }
                            }
                        };
                        self.reply(event, runtime, &msg).await?;
                    }
                    Err(err) => {
                        let msg = match locale {
                            ImLocale::En => format!(
                                "❌ Worktree cleanup failed for {repo_name} #{pr_number}: {}",
                                err.message
                            ),
                            ImLocale::ZhCn => format!(
                                "❌ 处理 {repo_name} #{pr_number} 工作树失败：{}",
                                err.message
                            ),
                            ImLocale::ZhTw => format!(
                                "❌ 處理 {repo_name} #{pr_number} 工作樹失敗：{}",
                                err.message
                            ),
                        };
                        self.reply(event, runtime, &msg).await?;
                    }
                }
            }
            ACTION_FORGE_DENY => {
                let label = serde_json::from_str::<ForgeDenyActionPayload>(&action.payload_json)
                    .map(|p| p.label)
                    .unwrap_or_else(|_| "Repo Hub action".to_string());
                let msg = match locale {
                    ImLocale::En => format!("❎ Canceled {label}."),
                    ImLocale::ZhCn => format!("❎ 已取消 {label}。"),
                    ImLocale::ZhTw => format!("❎ 已取消 {label}。"),
                };
                self.reply(event, runtime, &msg).await?;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}
