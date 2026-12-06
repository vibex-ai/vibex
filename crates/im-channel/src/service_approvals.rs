use super::*;

impl ImChannelService {
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn apply_resolution(
        &self,
        event: &ImInboundEvent,
        runtime: &ChannelRuntime,
        binding: &ImBindingRecord,
        request: &PermissionRequest,
        option: &PermissionResponseOption,
        principal: &ImPrincipalRecord,
        card_id: Option<&str>,
    ) -> VibexResult<String> {
        let resolution = PermissionResolution {
            request_id: request.id.clone(),
            session_id: request.session_id.clone(),
            response: option.response,
            responder_device_id: None,
            provider_resolution_id: Some(option.option_id.clone()),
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
        let stored = match option.response {
            PermissionResponseKind::Approve => "approved",
            PermissionResponseKind::Deny => "denied",
            PermissionResponseKind::AlwaysAllowForSession => "always_allowed",
        };
        let status = render::approval_result(self.locale(event), option.response);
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
        for (choice, kind, label) in [
            (
                ApprovalChoice::Approve,
                PermissionResponseKind::Approve,
                "Approve",
            ),
            (
                ApprovalChoice::Always,
                PermissionResponseKind::AlwaysAllowForSession,
                "Always allow",
            ),
            (ApprovalChoice::Deny, PermissionResponseKind::Deny, "Deny"),
        ] {
            let Some(option) = request
                .response_options
                .iter()
                .find(|option| option.response == kind)
            else {
                continue;
            };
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
            codes.push(format!("{label}: {short_code}"));
        }
        if buttons.is_empty() {
            return Ok(());
        }
        let mut text =
            render::permission_text(request, self.locale_for_channel(&binding.channel_id));
        text.push('\n');
        text.push_str(&codes.join(" · "));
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
        self.audit(
            &self.open()?,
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
        self.audit(
            &self.open()?,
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
