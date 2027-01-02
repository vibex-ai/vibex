use super::*;

impl VibexWorkbench {
    pub(in crate::app) fn add_composer_queue_edit_clipboard(
        &mut self,
        clipboard: VibexMessageClipboard,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !clipboard.is_supported() || self.composer_queue_editing_id.is_none() {
            return false;
        }
        let clipboard_bucket = self
            .config
            .as_ref()
            .map(|config| config.home_dir.join("clipboard-attachments"));
        let Some((insertion, attachments, serial)) = vibex_message_composer_insertion_in(
            &clipboard.text,
            &clipboard.attachments,
            self.composer_attachment_serial,
            clipboard_bucket.as_deref(),
        ) else {
            return false;
        };
        self.composer_attachment_serial = serial;
        self.composer_queue_edit_attachments.extend(attachments);
        self.composer_queue_edit_input.update(cx, |input, cx| {
            insert_composer_content(
                input,
                composer_content_with_mentions(&insertion, &clipboard.mentions),
                window,
                cx,
            );
            input.focus(window, cx);
        });
        cx.notify();
        true
    }

    /// Routes a file drop on the editing queue row into the queue edit buffer.
    ///
    /// The queue panel sits inside the composer's own drop region, so without
    /// this the drop would silently attach to the composer draft instead.
    pub(in crate::app) fn add_composer_queue_edit_paths(
        &mut self,
        paths: &ExternalPaths,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.composer_queue_editing_id.is_none() {
            return;
        }
        for path in paths.paths() {
            self.add_composer_queue_edit_path(path, None, window, cx);
        }
        cx.notify();
    }

    pub(in crate::app) fn add_composer_path(
        &mut self,
        path: &std::path::Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.add_composer_path_to(path, None, self.new_session_open, window, cx);
    }

    pub(in crate::app) fn add_composer_path_to(
        &mut self,
        path: &std::path::Path,
        label: Option<String>,
        new_session: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let label = label.unwrap_or_else(|| {
            path.file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("attachment")
                .to_string()
        });
        let path_string = path.to_string_lossy().to_string();
        let mime_type = attachment_mime_type(path);
        self.composer_attachment_serial = self.composer_attachment_serial.saturating_add(1);
        let serial = self.composer_attachment_serial;
        let marker = inline_composer_attachment_marker(serial);
        let inline_attachment = InlineComposerAttachment {
            attachment: ComposerAttachment {
                id: format!("attachment:{serial}"),
                label,
                path: Some(path_string),
                mime_type,
            },
            marker: marker.clone(),
        };
        let input = if new_session {
            self.new_session_attachments.push(inline_attachment);
            self.new_session_input.clone()
        } else {
            self.composer_attachments.push(inline_attachment);
            self.ensure_composer_input(window, cx)
        };
        input.update(cx, |input, cx| {
            input.replace(inline_composer_attachment_insertion(&marker), window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    pub(in crate::app) fn add_composer_paths(
        &mut self,
        paths: &ExternalPaths,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for path in paths.paths() {
            self.add_composer_path(path, window, cx);
        }
        cx.notify();
    }

    pub(in crate::app) fn persist_composer_image(
        &self,
        image: &Image,
    ) -> std::io::Result<std::path::PathBuf> {
        let Some(config) = self.config.as_ref() else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "isolated desktop home is unavailable",
            ));
        };
        persist_clipboard_image(&config.home_dir.join("clipboard-attachments"), image)
    }

    pub(in crate::app) fn add_composer_image_to(
        &mut self,
        image: &Image,
        new_session: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.persist_composer_image(image) {
            Ok(path) => self.add_composer_path_to(
                &path,
                Some(format!(
                    "{}.{}",
                    locale::text("Pasted image", "粘贴的图片", "貼上的圖片"),
                    image.format().extension()
                )),
                new_session,
                window,
                cx,
            ),
            Err(error) => {
                let message = format!("clipboard image capture failed: {error}");
                if new_session {
                    self.new_session_error = Some(message);
                } else {
                    self.agent_error = Some(message);
                }
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn add_composer_html_data_image(
        &mut self,
        html: &str,
        new_session: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((format, bytes)) = decode_html_data_image(html) else {
            return false;
        };
        self.add_composer_image_to(&Image::from_bytes(format, bytes), new_session, window, cx);
        true
    }

    pub(in crate::app) fn add_vibex_message_clipboard_to(
        &mut self,
        clipboard: VibexMessageClipboard,
        new_session: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !clipboard.is_supported() {
            return false;
        }
        let clipboard_bucket = self
            .config
            .as_ref()
            .map(|config| config.home_dir.join("clipboard-attachments"));
        let Some((insertion, attachments, serial)) = vibex_message_composer_insertion_in(
            &clipboard.text,
            &clipboard.attachments,
            self.composer_attachment_serial,
            clipboard_bucket.as_deref(),
        ) else {
            return false;
        };
        self.composer_attachment_serial = serial;
        let input = if new_session {
            self.new_session_attachments.extend(attachments);
            self.new_session_input.clone()
        } else {
            self.composer_attachments.extend(attachments);
            self.ensure_composer_input(window, cx)
        };
        input.update(cx, |input, cx| {
            insert_composer_content(
                input,
                composer_content_with_mentions(&insertion, &clipboard.mentions),
                window,
                cx,
            );
            input.focus(window, cx);
        });
        cx.notify();
        true
    }

    pub(in crate::app) fn persist_composer_pasted_text(
        &self,
        text: &str,
    ) -> std::io::Result<std::path::PathBuf> {
        let Some(config) = self.config.as_ref() else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "isolated desktop home is unavailable",
            ));
        };
        crate::pasted_text_preview::persist_clipboard_pasted_text(
            &config.home_dir.join("clipboard-attachments"),
            text,
        )
    }

    pub(in crate::app) fn add_composer_pasted_text_to(
        &mut self,
        text: &str,
        new_session: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Ok(path) = self.persist_composer_pasted_text(text) else {
            return false;
        };
        self.pasted_text_preview_cache.insert_for_path(&path, text);
        let label =
            crate::pasted_text_preview::pasted_text_attachment_label(text, self.resolved_locale());
        let path_string = path.to_string_lossy().to_string();
        self.composer_attachment_serial = self.composer_attachment_serial.saturating_add(1);
        let serial = self.composer_attachment_serial;
        let marker = inline_composer_attachment_marker(serial);
        let inline_attachment = InlineComposerAttachment {
            attachment: ComposerAttachment {
                id: format!("attachment:{serial}"),
                label,
                path: Some(path_string),
                mime_type: Some(vibex_core::PASTED_TEXT_ATTACHMENT_MIME_TYPE.to_string()),
            },
            marker: marker.clone(),
        };
        let input = if new_session {
            self.new_session_attachments.push(inline_attachment);
            self.new_session_input.clone()
        } else {
            self.composer_attachments.push(inline_attachment);
            self.ensure_composer_input(window, cx)
        };
        input.update(cx, |input, cx| {
            input.replace(inline_composer_attachment_insertion(&marker), window, cx);
            input.focus(window, cx);
        });
        cx.notify();
        true
    }

    pub(in crate::app) fn paste_composer_clipboard_to(
        &mut self,
        new_session: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(clipboard) = cx.read_from_clipboard() else {
            return false;
        };
        let mut captured = false;
        for entry in clipboard.into_entries() {
            match entry {
                ClipboardEntry::Image(image) => {
                    self.add_composer_image_to(&image, new_session, window, cx);
                    captured = true;
                }
                ClipboardEntry::ExternalPaths(paths) => {
                    for path in paths.paths() {
                        self.add_composer_path_to(path, None, new_session, window, cx);
                    }
                    captured = true;
                }
                ClipboardEntry::String(string) => {
                    if let Some(metadata) = string.metadata_json::<VibexMessageClipboard>()
                        && self.add_vibex_message_clipboard_to(metadata, new_session, window, cx)
                    {
                        captured = true;
                        continue;
                    }
                    let mut captured_image =
                        self.add_composer_html_data_image(&string.text, new_session, window, cx);
                    if let Some(metadata) = string.metadata.as_deref() {
                        captured_image |=
                            self.add_composer_html_data_image(metadata, new_session, window, cx);
                    }
                    if captured_image {
                        captured = true;
                        continue;
                    }
                    if crate::pasted_text_preview::should_collapse_pasted_text(&string.text)
                        && self.add_composer_pasted_text_to(&string.text, new_session, window, cx)
                    {
                        captured = true;
                    }
                }
            }
        }
        captured
    }

    pub(in crate::app) fn choose_composer_attachments(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.choose_composer_attachments_for(None, window, cx);
    }

    pub(in crate::app) fn choose_composer_attachments_for(
        &mut self,
        target_session_id: Option<VibexSessionId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.composer_attachment_task.is_some() {
            return;
        }
        let new_session = target_session_id.is_none() && self.new_session_open;
        let picker = gpui_tokio::Tokio::spawn(cx, async move {
            rfd::AsyncFileDialog::new()
                .set_title(locale::text("Attach files", "添加附件", "新增附件"))
                .pick_files()
                .await
        });
        self.composer_attachment_task = Some(cx.spawn_in(window, async move |entity, cx| {
            let paths = picker.await.ok().flatten();
            let _ = entity.update_in(cx, |this, window, cx| {
                this.composer_attachment_task = None;
                if let Some(paths) = paths {
                    if new_session {
                        for path in paths {
                            this.add_composer_path_to(path.path(), None, true, window, cx);
                        }
                    } else {
                        this.with_session_view_for_render(target_session_id.as_ref(), |this| {
                            for path in paths {
                                this.add_composer_path_to(path.path(), None, false, window, cx);
                            }
                        });
                        this.notify_composer_view(target_session_id.as_ref(), cx);
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(in crate::app) fn choose_attachment_save_copy(
        &mut self,
        source: String,
        label: String,
        cx: &mut Context<Self>,
    ) {
        if self.composer_attachment_task.is_some() {
            return;
        }
        let suggested_name = safe_attachment_file_name(&label, &source);
        let dialog_title = locale::text("Save image", "保存图片", "儲存圖片");
        let save_task = gpui_tokio::Tokio::spawn(cx, async move {
            let destination = rfd::AsyncFileDialog::new()
                .set_title(dialog_title)
                .set_file_name(&suggested_name)
                .save_file()
                .await;
            let Some(destination) = destination else {
                return Ok(None);
            };
            std::fs::copy(&source, destination.path())?;
            Ok::<_, std::io::Error>(Some(destination.path().to_path_buf()))
        });
        self.composer_attachment_task = Some(cx.spawn(async move |entity, cx| {
            let outcome = save_task.await;
            let _ = entity.update(cx, |this, cx| {
                this.composer_attachment_task = None;
                match outcome {
                    Ok(Ok(Some(destination))) => {
                        this.persistence_note = Some(format!(
                            "Saved image copy to {}",
                            destination.to_string_lossy()
                        ));
                    }
                    Ok(Ok(None)) => {}
                    Ok(Err(error)) => {
                        this.agent_error = Some(format!("image save failed: {error}"));
                    }
                    Err(error) => {
                        this.agent_error = Some(format!("image save task failed: {error}"));
                    }
                }
                cx.notify();
            });
        }));
    }

    /// Activate one attachment of a message, from its thumbnail or file card.
    ///
    /// The body's inline label dispatches the same two actions, so every
    /// surface that represents an attachment opens the same thing.
    pub(in crate::app) fn open_user_message_attachment(
        &mut self,
        action: UserMessageAttachmentAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_user_message_attachment_for_row(None, action, window, cx);
    }

    pub(in crate::app) fn open_user_message_attachment_for_row(
        &mut self,
        locator: Option<&UserMessageRowAttachmentLocator>,
        action: UserMessageAttachmentAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            UserMessageAttachmentAction::PreviewImage(attachment) => {
                if let Some(attachment) =
                    self.resolve_user_message_image_preview_target(locator, attachment)
                {
                    self.open_message_attachment_preview(attachment, window, cx);
                }
            }
            UserMessageAttachmentAction::PreviewPastedText(attachment) => {
                if let Some(attachment) =
                    self.resolve_user_message_image_preview_target(locator, attachment)
                {
                    self.open_message_pasted_text_preview(attachment, Some(window), cx);
                }
            }
            UserMessageAttachmentAction::OpenFile(path) => self.open_code_file(path, window, cx),
            UserMessageAttachmentAction::RevealUiSurface(surface_id) => {
                self.reveal_ui_surface_in_timeline(&surface_id, cx)
            }
        }
    }

    pub(in crate::app) fn user_message_row_attachment_locator(
        &self,
        row: &TimelineRow,
    ) -> UserMessageRowAttachmentLocator {
        UserMessageRowAttachmentLocator {
            row_id: row.id.clone(),
            item_ids: row.item_ids.clone(),
            first_sequence: row.first_sequence,
            last_sequence: row.last_sequence,
            session_id: self
                .active_timeline()
                .session_id
                .clone()
                .or_else(|| self.view_session_id.clone()),
            child_session: self.child_agent_render_session.clone(),
        }
    }

    pub(in crate::app) fn resolve_user_message_attachments_slice_for_locator<'a>(
        &'a self,
        locator: &UserMessageRowAttachmentLocator,
    ) -> &'a [MessageAttachment] {
        if let Some(child_session_id) = locator.child_session.as_ref()
            && let Some(state) = self.child_agent_timelines.get(child_session_id.as_str())
        {
            let referenced = |item: &&vibex_core::TimelineItem| {
                locator.item_ids.iter().any(|id| id == item.id.as_str())
            };
            let matched = timeline_item_at_sequence(&state.timeline.items, locator.last_sequence)
                .filter(referenced)
                .or_else(|| {
                    timeline_item_at_sequence(&state.timeline.items, locator.first_sequence)
                        .filter(referenced)
                })
                .or_else(|| {
                    locator
                        .item_ids
                        .iter()
                        .filter_map(|id| {
                            state
                                .timeline
                                .items
                                .iter()
                                .find(|item| item.id.as_str() == id)
                        })
                        .max_by_key(|item| item.sequence)
                });
            if let Some(vibex_core::TimelinePayload::UserMessage(message)) =
                matched.map(|item| &item.payload)
                && !message.attachments.is_empty()
            {
                return message.attachments.as_slice();
            }
        } else {
            let timeline_items: Option<&[vibex_core::TimelineItem]> =
                match locator.session_id.as_ref() {
                    Some(session_id) if self.timeline.session_id.as_ref() == Some(session_id) => {
                        Some(&self.timeline.items)
                    }
                    Some(session_id) => self
                        .session_views
                        .get(session_id.as_str())
                        .map(|view| view.timeline.items.as_slice()),
                    None => Some(&self.timeline.items),
                };
            if let Some(items) = timeline_items {
                let referenced = |item: &&vibex_core::TimelineItem| {
                    locator.item_ids.iter().any(|id| id == item.id.as_str())
                };
                let matched = timeline_item_at_sequence(items, locator.last_sequence)
                    .filter(referenced)
                    .or_else(|| {
                        timeline_item_at_sequence(items, locator.first_sequence).filter(referenced)
                    })
                    .or_else(|| {
                        locator.item_ids.iter().find_map(|id| {
                            items.iter().find(|item| {
                                item.id.as_str() == id
                                    && matches!(
                                        item.payload,
                                        vibex_core::TimelinePayload::UserMessage(_)
                                    )
                            })
                        })
                    });
                if let Some(vibex_core::TimelinePayload::UserMessage(message)) =
                    matched.map(|item| &item.payload)
                    && !message.attachments.is_empty()
                {
                    return message.attachments.as_slice();
                }
            }
        }
        let optimistic_session = locator
            .session_id
            .as_ref()
            .or(locator.child_session.as_ref())
            .or(self.view_session_id.as_ref())
            .or(self.selected_session_id.as_ref());
        if let Some(session_id) = optimistic_session
            && let Some(rows) = self.optimistic_user_messages.get(session_id.as_str())
            && let Some(message) = rows.iter().find(|message| {
                locator
                    .item_ids
                    .iter()
                    .any(|item_id| item_id == message.item_id.as_str())
            })
        {
            return message.attachments.as_slice();
        }
        &[]
    }

    pub(in crate::app) fn resolve_user_message_attachments_for_locator(
        &self,
        locator: &UserMessageRowAttachmentLocator,
    ) -> Vec<MessageAttachment> {
        self.resolve_user_message_attachments_slice_for_locator(locator)
            .to_vec()
    }

    pub(in crate::app) fn resolve_user_message_attachment_at(
        &self,
        locator: &UserMessageRowAttachmentLocator,
        index: usize,
    ) -> Option<MessageAttachment> {
        self.resolve_user_message_attachments_slice_for_locator(locator)
            .get(index)
            .cloned()
    }

    pub(in crate::app) fn resolve_user_message_image_preview_target(
        &self,
        locator: Option<&UserMessageRowAttachmentLocator>,
        target: UserMessageImagePreviewTarget,
    ) -> Option<MessageAttachment> {
        match target {
            UserMessageImagePreviewTarget::Owned(attachment) => Some(attachment),
            UserMessageImagePreviewTarget::AttachmentIndex(index) => {
                locator.and_then(|loc| self.resolve_user_message_attachment_at(loc, index))
            }
        }
    }

    pub(crate) fn ensure_pasted_text_preview_editor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<gpui_component::input::EditorState>> {
        let (existing, content, soft_wrap) = {
            let preview = self.pasted_text_preview.as_ref()?;
            (
                preview.editor.clone(),
                preview.content.clone(),
                preview.soft_wrap,
            )
        };
        if let Some(editor) = existing {
            return Some(editor);
        }
        let state = cx.new(|cx| {
            let mut state = gpui_component::input::EditorState::new(window, cx)
                .searchable(false)
                .soft_wrap(soft_wrap)
                .tab_size(gpui_component::input::TabSize {
                    tab_size: 4,
                    hard_tabs: false,
                })
                .scroll_beyond_last_line(Some(2));
            state.set_value(content, window, cx);
            state
        });
        let initial_value = state.read(cx).value().to_string();
        let initial_stats =
            crate::pasted_text_preview::rope_pasted_text_stats(state.read(cx).text());
        let subscription = cx.subscribe_in(
            &state,
            window,
            |this, editor, event: &gpui_component::input::InputEvent, window, cx| match event {
                gpui_component::input::InputEvent::Change => {
                    this.sync_active_pasted_text_preview_from_editor(editor, cx);
                }
                gpui_component::input::InputEvent::PressEnter {
                    secondary: true, ..
                } => {
                    let should_save = this
                        .pasted_text_preview
                        .as_ref()
                        .is_some_and(|preview| preview.editable() && preview.dirty);
                    let editable = this
                        .pasted_text_preview
                        .as_ref()
                        .is_some_and(|preview| preview.editable());
                    if should_save {
                        this.save_active_pasted_text_preview(Some(window), cx);
                    } else if editable {
                        this.close_pasted_text_preview(Some(window), cx);
                    }
                }
                gpui_component::input::InputEvent::PressEnter { .. }
                | gpui_component::input::InputEvent::Focus
                | gpui_component::input::InputEvent::Blur => {}
            },
        );
        state.update(cx, |editor, cx| editor.focus(window, cx));
        if let Some(preview) = self.pasted_text_preview.as_mut() {
            preview.original_content = initial_value.clone();
            preview.content = initial_value;
            preview.stats = initial_stats;
            preview.dirty = false;
            preview.editor = Some(state.clone());
            preview.editor_subscription = Some(subscription);
        }
        Some(state)
    }

    pub(in crate::app) fn open_pasted_text_preview(
        &mut self,
        label: String,
        content: String,
        target: Option<crate::pasted_text_preview::ComposerPasteTarget>,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let focus_handle = cx.focus_handle();
        let state = crate::pasted_text_preview::PastedTextPreviewState::new(
            label,
            content,
            target,
            focus_handle,
        );
        self.pasted_text_preview = Some(state);
        if let Some(window) = window {
            self.ensure_pasted_text_preview_editor(window, cx);
        }
        cx.notify();
    }

    pub(in crate::app) fn open_composer_pasted_text_preview(
        &mut self,
        attachment: ComposerAttachment,
        target: Option<crate::pasted_text_preview::ComposerPasteTarget>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let message_attachment = MessageAttachment {
            label: attachment.label.clone(),
            mime_type: attachment.mime_type.clone(),
            uri: attachment
                .path
                .as_ref()
                .map(|path| format!("file://{path}")),
            inline_text_offset: None,
        };
        let Some(content) = vibex_core::read_pasted_text_attachment_content(&message_attachment)
        else {
            self.agent_error = Some(format!(
                "pasted text preview failed: `{}` could not be read",
                attachment.label
            ));
            cx.notify();
            return;
        };
        self.open_pasted_text_preview(attachment.label, content, target, Some(window), cx);
    }

    pub(in crate::app) fn open_bot_composer_pasted_text_preview(
        &mut self,
        scope_key: String,
        index: usize,
        attachment: MessageAttachment,
        cx: &mut Context<Self>,
    ) {
        let Some(content) = vibex_core::read_pasted_text_attachment_content(&attachment) else {
            self.agent_error = Some(format!(
                "pasted text preview failed: `{}` could not be read",
                attachment.display_label()
            ));
            cx.notify();
            return;
        };
        let label = attachment.display_label().to_string();
        let target = crate::pasted_text_preview::ComposerPasteTarget::BotComposer {
            scope_key,
            index,
            original_uri: attachment.uri,
        };
        self.open_pasted_text_preview(label, content, Some(target), None, cx);
    }

    pub(in crate::app) fn open_message_pasted_text_preview(
        &mut self,
        attachment: MessageAttachment,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let Some(content) = vibex_core::read_pasted_text_attachment_content(&attachment) else {
            self.agent_error = Some(format!(
                "pasted text preview failed: `{}` could not be read",
                attachment.display_label()
            ));
            cx.notify();
            return;
        };
        let label = attachment.display_label().to_string();
        self.open_pasted_text_preview(label, content, None, window, cx);
    }

    fn restore_focus_for_pasted_text_target(
        &mut self,
        target: &crate::pasted_text_preview::ComposerPasteTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match target {
            crate::pasted_text_preview::ComposerPasteTarget::MainComposer {
                session_id, ..
            } => {
                self.with_session_view_for_render(session_id.as_ref(), |this| {
                    let input = this.ensure_composer_input(window, cx);
                    input.update(cx, |input, cx| input.focus(window, cx));
                });
            }
            crate::pasted_text_preview::ComposerPasteTarget::NewSession { .. } => {
                self.new_session_input
                    .update(cx, |input, cx| input.focus(window, cx));
            }
            crate::pasted_text_preview::ComposerPasteTarget::UserMessageEdit { .. } => {
                self.user_message_edit_input
                    .update(cx, |input, cx| input.focus(window, cx));
            }
            crate::pasted_text_preview::ComposerPasteTarget::QueueEdit { .. } => {
                self.composer_queue_edit_input
                    .update(cx, |input, cx| input.focus(window, cx));
            }
            crate::pasted_text_preview::ComposerPasteTarget::BotComposer { .. } => {}
        }
    }

    pub(crate) fn close_pasted_text_preview(
        &mut self,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        if let Some(preview) = self.pasted_text_preview.take() {
            if let (Some(target), Some(window)) = (preview.target.as_ref(), window) {
                self.restore_focus_for_pasted_text_target(target, window, cx);
            }
            cx.notify();
        }
    }

    pub(crate) fn sync_active_pasted_text_preview_from_editor(
        &mut self,
        editor: &Entity<gpui_component::input::EditorState>,
        cx: &mut Context<Self>,
    ) {
        let locale = self.resolved_locale();
        let Some(preview) = self.pasted_text_preview.as_mut() else {
            return;
        };
        if preview.editor.as_ref() != Some(editor) {
            return;
        }
        preview.sync_from_rope(editor.read(cx).text(), locale);
        cx.notify();
    }

    fn active_pasted_text_preview_content(&self, cx: &App) -> Option<String> {
        let preview = self.pasted_text_preview.as_ref()?;
        Some(
            preview
                .editor
                .as_ref()
                .map(|editor| editor.read(cx).value().to_string())
                .unwrap_or_else(|| preview.content.clone()),
        )
    }

    pub(crate) fn toggle_pasted_text_preview_wrap(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(preview) = self.pasted_text_preview.as_mut() else {
            return;
        };
        preview.soft_wrap = !preview.soft_wrap;
        let wrap = preview.soft_wrap;
        if let Some(editor) = preview.editor.clone() {
            editor.update(cx, |state, cx| state.set_soft_wrap(wrap, window, cx));
        }
        cx.notify();
    }

    pub(crate) fn copy_active_pasted_text_preview(&mut self, cx: &mut Context<Self>) {
        let Some(content) = self.active_pasted_text_preview_content(cx) else {
            return;
        };
        if content.is_empty() {
            return;
        }
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(content));
        if let Some(preview) = self.pasted_text_preview.as_mut() {
            preview.copied = true;
        }
        cx.notify();
    }

    pub(crate) fn save_active_pasted_text_preview(
        &mut self,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(content) = self.active_pasted_text_preview_content(cx) else {
            return false;
        };
        let (target, dirty) = match self.pasted_text_preview.as_ref() {
            Some(preview) => (preview.target.clone(), preview.dirty),
            None => return false,
        };
        let Some(target) = target else {
            return false;
        };
        if !dirty
            || content.is_empty()
            || content.len() > vibex_core::MAX_PASTED_TEXT_ATTACHMENT_BYTES
        {
            return false;
        }
        let path = match self.persist_composer_pasted_text(&content) {
            Ok(path) => path,
            Err(error) => {
                if let Some(preview) = self.pasted_text_preview.as_mut() {
                    preview.save_error = Some(error.to_string());
                }
                cx.notify();
                return false;
            }
        };
        self.pasted_text_preview_cache
            .insert_for_path(&path, &content);
        let new_label = crate::pasted_text_preview::pasted_text_attachment_label(
            &content,
            self.resolved_locale(),
        );
        let new_path = path.to_string_lossy().to_string();
        let mime_type = Some(vibex_core::PASTED_TEXT_ATTACHMENT_MIME_TYPE.to_string());

        match &target {
            crate::pasted_text_preview::ComposerPasteTarget::MainComposer {
                session_id,
                attachment_id,
            } => {
                self.with_session_view_for_render(session_id.as_ref(), |this| {
                    if let Some(item) = this
                        .composer_attachments
                        .iter_mut()
                        .find(|item| item.attachment.id == *attachment_id)
                    {
                        item.attachment.label = new_label.clone();
                        item.attachment.path = Some(new_path.clone());
                        item.attachment.mime_type = mime_type.clone();
                        this.remember_composer_draft(cx);
                    }
                });
            }
            crate::pasted_text_preview::ComposerPasteTarget::NewSession { attachment_id } => {
                if let Some(item) = self
                    .new_session_attachments
                    .iter_mut()
                    .find(|item| item.attachment.id == *attachment_id)
                {
                    item.attachment.label = new_label;
                    item.attachment.path = Some(new_path);
                    item.attachment.mime_type = mime_type;
                }
            }
            crate::pasted_text_preview::ComposerPasteTarget::UserMessageEdit { attachment_id } => {
                if let Some(item) = self.inline_user_message_edit.as_mut().and_then(|edit| {
                    edit.attachments
                        .iter_mut()
                        .find(|item| item.attachment.id == *attachment_id)
                }) {
                    item.attachment.label = new_label;
                    item.attachment.path = Some(new_path);
                    item.attachment.mime_type = mime_type;
                }
            }
            crate::pasted_text_preview::ComposerPasteTarget::QueueEdit { attachment_id } => {
                if let Some(item) = self
                    .composer_queue_edit_attachments
                    .iter_mut()
                    .find(|item| item.attachment.id == *attachment_id)
                {
                    item.attachment.label = new_label;
                    item.attachment.path = Some(new_path);
                    item.attachment.mime_type = mime_type;
                }
            }
            crate::pasted_text_preview::ComposerPasteTarget::BotComposer {
                scope_key,
                index,
                original_uri,
            } => {
                if let Some(list) = self.bot_shell.composer_attachments.get_mut(scope_key) {
                    let target_index = (*index < list.len()
                        && vibex_core::is_pasted_text_attachment(&list[*index])
                        && (original_uri.is_none() || list[*index].uri == *original_uri))
                        .then_some(*index)
                        .or_else(|| {
                            original_uri.as_ref().and_then(|uri| {
                                list.iter().position(|att| {
                                    vibex_core::is_pasted_text_attachment(att)
                                        && att.uri.as_deref() == Some(uri.as_str())
                                })
                            })
                        });
                    if let Some(att) = target_index.and_then(|i| list.get_mut(i)) {
                        att.label = new_label;
                        att.uri = Some(format!("file://{}", path.display()));
                        att.mime_type = mime_type;
                    }
                }
            }
        }

        self.pasted_text_preview = None;
        if let Some(window) = window {
            self.restore_focus_for_pasted_text_target(&target, window, cx);
        }
        cx.notify();
        true
    }

    pub(crate) fn expand_active_pasted_text_into_composer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(content) = self.active_pasted_text_preview_content(cx) else {
            return;
        };
        if content.is_empty() {
            return;
        }
        let Some(preview) = self.pasted_text_preview.take() else {
            return;
        };
        let Some(target) = preview.target.filter(|target| target.supports_expand()) else {
            cx.notify();
            return;
        };
        match target {
            crate::pasted_text_preview::ComposerPasteTarget::MainComposer {
                session_id,
                attachment_id,
            } => {
                self.with_session_view_for_render(session_id.as_ref(), |this| {
                    let marker = this
                        .composer_attachments
                        .iter()
                        .find(|item| item.attachment.id == attachment_id)
                        .map(|item| item.marker.clone());
                    if let Some(marker) = marker {
                        let input = this.ensure_composer_input(window, cx);
                        let text = input.read(cx).value().to_string();
                        if let Some(start) = text.find(&marker) {
                            let range = inline_composer_attachment_padded_range(
                                &text,
                                start..start + marker.len(),
                            );
                            input.update(cx, |input, cx| {
                                input.set_selected_range(range, cx);
                                input.replace(content.clone(), window, cx);
                                input.focus(window, cx);
                            });
                            this.sync_inline_composer_attachments(false, cx);
                        }
                    }
                });
            }
            crate::pasted_text_preview::ComposerPasteTarget::NewSession { attachment_id } => {
                let marker = self
                    .new_session_attachments
                    .iter()
                    .find(|item| item.attachment.id == attachment_id)
                    .map(|item| item.marker.clone());
                if let Some(marker) = marker {
                    let text = self.new_session_input.read(cx).value().to_string();
                    if let Some(start) = text.find(&marker) {
                        let range = inline_composer_attachment_padded_range(
                            &text,
                            start..start + marker.len(),
                        );
                        self.new_session_input.update(cx, |input, cx| {
                            input.set_selected_range(range, cx);
                            input.replace(content, window, cx);
                            input.focus(window, cx);
                        });
                        self.sync_inline_composer_attachments(true, cx);
                    }
                }
            }
            crate::pasted_text_preview::ComposerPasteTarget::UserMessageEdit { attachment_id } => {
                let marker = self
                    .inline_user_message_edit
                    .as_ref()
                    .and_then(|edit| {
                        edit.attachments
                            .iter()
                            .find(|item| item.attachment.id == attachment_id)
                    })
                    .map(|item| item.marker.clone());
                if let Some(marker) = marker {
                    let text = self.user_message_edit_input.read(cx).value().to_string();
                    if let Some(start) = text.find(&marker) {
                        let range = inline_composer_attachment_padded_range(
                            &text,
                            start..start + marker.len(),
                        );
                        self.user_message_edit_input.update(cx, |input, cx| {
                            input.set_selected_range(range, cx);
                            input.replace(content, window, cx);
                            input.focus(window, cx);
                        });
                    }
                }
            }
            crate::pasted_text_preview::ComposerPasteTarget::QueueEdit { attachment_id } => {
                let marker = self
                    .composer_queue_edit_attachments
                    .iter()
                    .find(|item| item.attachment.id == attachment_id)
                    .map(|item| item.marker.clone());
                if let Some(marker) = marker {
                    let text = self.composer_queue_edit_input.read(cx).value().to_string();
                    if let Some(start) = text.find(&marker) {
                        let range = inline_composer_attachment_padded_range(
                            &text,
                            start..start + marker.len(),
                        );
                        self.composer_queue_edit_input.update(cx, |input, cx| {
                            input.set_selected_range(range, cx);
                            input.replace(content, window, cx);
                            input.focus(window, cx);
                        });
                    }
                }
            }
            crate::pasted_text_preview::ComposerPasteTarget::BotComposer { .. } => {}
        }
        cx.notify();
    }

    /// Open a picture a message carries, wherever its bytes live.
    ///
    /// The desktop's own paste is a `file://` path and goes straight to the
    /// preview. A picture pasted on a client that only has the pixels — the
    /// TUI's clipboard, a phone's picker — travels as a `data:` URL, which the
    /// preview cannot read; its bytes are written into the home's attachment
    /// bucket first, so the reader sees the picture instead of a label that
    /// does nothing.
    pub(in crate::app) fn open_message_attachment_preview(
        &mut self,
        attachment: MessageAttachment,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_message_attachment_preview_without_window(attachment, cx);
    }

    pub(super) fn open_message_attachment_preview_without_window(
        &mut self,
        attachment: MessageAttachment,
        cx: &mut Context<Self>,
    ) {
        let mut composer_attachment = composer_attachment_from_message(
            &attachment,
            format!("message-attachment:{}", attachment.label),
        );
        if composer_attachment.path.is_none() {
            let clipboard_bucket = self
                .config
                .as_ref()
                .map(|config| config.home_dir.join("clipboard-attachments"));
            match message_attachment_image_file(&attachment, clipboard_bucket.as_deref()) {
                Some(path) => composer_attachment.path = Some(path.to_string_lossy().into_owned()),
                None => {
                    self.agent_error = Some(format!(
                        "image preview failed: `{}` is not a readable picture",
                        attachment.label
                    ));
                    cx.notify();
                    return;
                }
            }
        }
        self.open_attachment_preview_without_window(composer_attachment, false, cx);
    }

    pub(in crate::app) fn open_attachment_preview(
        &mut self,
        attachment: ComposerAttachment,
        editable: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_attachment_preview_without_window(attachment, editable, cx);
    }

    pub(super) fn open_attachment_preview_without_window(
        &mut self,
        attachment: ComposerAttachment,
        editable: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = attachment.path.clone().filter(|_| attachment.is_image()) else {
            return;
        };
        let Some(_format) =
            attachment_preview_image_format(Path::new(&path), attachment.mime_type.as_deref())
        else {
            return;
        };
        let edit_buffer = editable
            .then(|| {
                decode_attachment_editor_image(Path::new(&path))
                    .ok()
                    .map(Arc::new)
            })
            .flatten();
        let can_edit = editable && edit_buffer.is_some();
        // The preview draws the file it already has, so opening it does not
        // encode a PNG nobody asked for. Only the editor needs the decoded
        // working pixels.
        let intrinsic_size = image::image_dimensions(&path).ok();
        let new_image_source =
            Arc::<std::path::Path>::from(std::path::PathBuf::from(path).into_boxed_path());
        // Opening another picture replaces whatever preview was on screen; its
        // working texture still holds a sprite-atlas entry that only a window
        // can release, so it is parked for the next frame instead of dropped.
        if let Some(mut previous) = self.attachment_image_preview.take() {
            self.preview_texture_graveyard
                .append(&mut previous.take_pending_textures());
            if let Some(rendered) = previous.rendered.take() {
                self.preview_texture_graveyard.push(rendered.render);
            }
            if previous.image_source != new_image_source {
                gpui::ImageSource::Resource(gpui::Resource::Path(previous.image_source))
                    .remove_asset(cx);
            }
        }
        self.attachment_image_preview = Some(AttachmentImagePreviewState {
            attachment,
            image_source: new_image_source,
            edit_buffer,
            edit_session: None,
            intrinsic_size,
            zoom: 1.0,
            pan_x: 0.0,
            pan_y: 0.0,
            drag: None,
            editable: can_edit,
            editing: false,
            tool: ImageEditTool::Brush,
            edit_drag: None,
            edit_drag_base: None,
            rendered: None,
            pending_texture_drop: Vec::new(),
        });
        self.composer_runtime_menu_open = false;
        cx.notify();
    }

    /// Open a workspace image from a session transcript in the full-window
    /// preview used by attachments.
    pub(in crate::app) fn open_session_image_preview(
        &mut self,
        path: PathBuf,
        label: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(image_format) = attachment_preview_image_format(&path, None) else {
            return;
        };
        let label = if label.trim().is_empty() {
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Image".to_string())
        } else {
            label
        };
        let attachment = ComposerAttachment {
            id: format!("session-image:{}", path.display()),
            label,
            path: Some(path.to_string_lossy().into_owned()),
            mime_type: Some(image_format.mime_type().to_string()),
        };
        self.open_attachment_preview(attachment, false, window, cx);
    }

    /// The Markdown plugin that lets one session's transcript show images from
    /// its workspace. `None` when there is no workspace to resolve against.
    ///
    /// The column width the thumbnail may use comes from the session's own
    /// content box, so a figure shrinks with the pane rather than overflowing a
    /// narrow one. Before the first layout it falls back to the cap, which is
    /// what the renderer will settle on for a comfortable pane.
    pub(in crate::app) fn session_image_plugin(
        &self,
        entity: WeakEntity<Self>,
    ) -> Option<session_images::SessionImagePlugin> {
        let session = self.view_session()?;
        let workspace_root = session.workspace_root.trim();
        if workspace_root.is_empty() {
            return None;
        }
        let workspace_id = session.workspace_id.clone();
        let reveal_entity = entity.clone();
        let open: session_images::SessionImageOpen = Arc::new(move |path, label, window, cx| {
            let _ = entity.update(cx, |this, cx| {
                this.open_session_image_preview(path, label, window, cx);
            });
        });
        let reveal: session_images::SessionImageReveal =
            Arc::new(move |relative_path, window, cx| {
                let _ = reveal_entity.update(cx, |this, cx| {
                    this.reveal_session_image_in_files(&relative_path, window, cx);
                });
            });
        let mut plugin = session_images::SessionImagePlugin::new(
            PathBuf::from(workspace_root),
            self.estimated_timeline_content_width(),
            open,
            reveal,
        );
        if self.remote_client.is_some() {
            let cache = self.remote_image_cache.clone();
            let fetch_tx = self.remote_image_fetch_tx.clone();
            let revision = self.remote_image_cache_revision;
            let resolver: session_images::SessionImageRemoteResolver =
                Arc::new(move |relative_path: &str| {
                    let key = (workspace_id.as_str().to_string(), relative_path.to_string());
                    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
                    match guard.get(&key) {
                        Some(RemoteWorkspaceImageCacheEntry::Ready(local_path))
                            if local_path.is_file() =>
                        {
                            Some(local_path.clone())
                        }
                        Some(
                            RemoteWorkspaceImageCacheEntry::Loading
                            | RemoteWorkspaceImageCacheEntry::Failed,
                        ) => None,
                        _ => {
                            guard.insert(key, RemoteWorkspaceImageCacheEntry::Loading);
                            let _ =
                                fetch_tx.send((workspace_id.clone(), relative_path.to_string()));
                            None
                        }
                    }
                });
            plugin = plugin.with_remote_resolver(resolver, revision);
        }
        Some(plugin)
    }

    pub(in crate::app) fn known_inline_entities(
        &self,
    ) -> Vec<vibex_ui::inline_token::KnownInlineEntity> {
        let mut entities = Vec::with_capacity(
            self.agent_snapshots.len() + self.bot_shell.bots.len() + self.sessions.len(),
        );
        for agent in &self.agent_snapshots {
            let label = agent.label.trim();
            if label.is_empty() {
                continue;
            }
            entities.push(vibex_ui::inline_token::KnownInlineEntity {
                kind: vibex_ui::inline_token::InlineTokenKind::Agent,
                name: label.to_string(),
                target: format!("vibex://agent/{}", agent.id.as_str()),
                agent_identity: Some(agent_brand_identity(agent)),
            });
        }
        for bot in &self.bot_shell.bots {
            let name = bot.name.trim();
            if name.is_empty() {
                continue;
            }
            entities.push(vibex_ui::inline_token::KnownInlineEntity {
                kind: vibex_ui::inline_token::InlineTokenKind::Bot,
                name: name.to_string(),
                target: format!("vibex://bot/{}", bot.id.as_str()),
                agent_identity: None,
            });
        }
        for session in &self.sessions {
            if self.is_bot_session_record(session) {
                continue;
            }
            let title = session.title.trim();
            if title.is_empty() {
                continue;
            }
            entities.push(vibex_ui::inline_token::KnownInlineEntity {
                kind: vibex_ui::inline_token::InlineTokenKind::Session,
                name: title.to_string(),
                target: format!("vibex://session/{}", session.id.as_str()),
                agent_identity: None,
            });
        }
        let active_side_chat_id = self.selected_session_side_chat_id();
        if let Some(side_id) = active_side_chat_id.as_deref()
            && let Some(session) = self.side_chat_sessions_by_id.get(side_id)
        {
            let title = session.title.trim();
            if !title.is_empty() {
                let parent_title = self.side_chat_parent_title(side_id);
                let display_name = vibex_ui::inline_token::format_side_chat_mention_label(
                    title,
                    parent_title.as_deref(),
                );
                entities.push(vibex_ui::inline_token::KnownInlineEntity {
                    kind: vibex_ui::inline_token::InlineTokenKind::Session,
                    name: display_name,
                    target: format!("vibex://session/{}", session.id.as_str()),
                    agent_identity: None,
                });
            }
        }
        for (id, session) in &self.side_chat_sessions_by_id {
            if active_side_chat_id.as_deref() == Some(id.as_str()) {
                continue;
            }
            let title = session.title.trim();
            if title.is_empty() {
                continue;
            }
            let parent_title = self.side_chat_parent_title(id);
            let display_name = vibex_ui::inline_token::format_side_chat_mention_label(
                title,
                parent_title.as_deref(),
            );
            entities.push(vibex_ui::inline_token::KnownInlineEntity {
                kind: vibex_ui::inline_token::InlineTokenKind::Session,
                name: display_name,
                target: format!("vibex://session/{}", session.id.as_str()),
                agent_identity: None,
            });
        }
        for side_id in self.discovered_side_chat_parents.keys() {
            if self.side_chat_sessions_by_id.contains_key(side_id) {
                continue;
            }
            let parent_title = self.side_chat_parent_title(side_id);
            let display_name = vibex_ui::inline_token::format_side_chat_mention_label(
                locale::text("Side Chat", "侧聊", "側聊"),
                parent_title.as_deref(),
            );
            entities.push(vibex_ui::inline_token::KnownInlineEntity {
                kind: vibex_ui::inline_token::InlineTokenKind::Session,
                name: display_name,
                target: format!("vibex://session/{side_id}"),
                agent_identity: None,
            });
        }
        entities
    }

    pub(in crate::app) fn bot_inline_avatars(
        &self,
    ) -> Arc<BTreeMap<String, vibex_core::BotAvatar>> {
        let mut avatars = BTreeMap::new();
        for bot in &self.bot_shell.bots {
            avatars.insert(bot.id.as_str().to_string(), bot.avatar.clone());
        }
        Arc::new(avatars)
    }

    pub(in crate::app) fn workspace_file_index(
        &self,
        _cx: &App,
    ) -> Arc<vibex_ui::file_preview::WorkspaceFileIndex> {
        let session = self.view_session();
        let workspace_id = session.map(|session| &session.workspace_id);
        let workspace_root = session
            .map(|session| session.workspace_root.clone())
            .or_else(|| self.composer_attachment_workspace_root());
        self.code_workspace_file_index_snapshot
            .borrow_mut()
            .index_for(workspace_id, workspace_root.as_deref())
    }

    pub(in crate::app) fn workspace_file_index_fingerprint(&self) -> u64 {
        let session = self.view_session();
        let workspace_id = session.map(|session| &session.workspace_id);
        let workspace_root = session
            .map(|session| session.workspace_root.clone())
            .or_else(|| self.composer_attachment_workspace_root());
        self.code_workspace_file_index_snapshot
            .borrow_mut()
            .fingerprint_for(workspace_id, workspace_root.as_deref())
    }

    pub(in crate::app) fn file_hover_workspace_scope_for(
        &self,
        workspace_id: Option<&vibex_core::WorkspaceId>,
        workspace_root: Option<&str>,
        _cx: &App,
    ) -> String {
        if let Some(workspace_id) = workspace_id
            .cloned()
            .or_else(|| {
                self.view_session()
                    .map(|session| session.workspace_id.clone())
            })
            .or_else(|| {
                self.code_workspace_file_index_snapshot
                    .borrow()
                    .workspace_id
                    .clone()
            })
        {
            return format!("ws:{}", workspace_id.as_str());
        }
        workspace_root
            .map(str::to_string)
            .or_else(|| {
                self.view_session()
                    .map(|session| session.workspace_root.clone())
            })
            .map(|root| format!("root:{root}"))
            .unwrap_or_else(|| "local".to_string())
    }

    pub(in crate::app) fn request_file_hover_preview(
        &mut self,
        target: crate::file_hover_preview::FileHoverTarget,
        workspace_id_override: Option<vibex_core::WorkspaceId>,
        workspace_root_override: Option<String>,
        force: bool,
        cx: &mut Context<Self>,
    ) {
        let workspace_id = workspace_id_override
            .or_else(|| {
                self.view_session()
                    .map(|session| session.workspace_id.clone())
            })
            .or_else(|| self.code_workbench.read(cx).workspace_id());
        let workspace_root = workspace_root_override
            .or_else(|| {
                self.view_session()
                    .map(|session| session.workspace_root.clone())
            })
            .or_else(|| self.composer_attachment_workspace_root());
        let scope = self.file_hover_workspace_scope_for(
            workspace_id.as_ref(),
            workspace_root.as_deref(),
            cx,
        );
        let effective_dir = target.is_directory
            || self
                .file_hover_preview
                .is_detected_directory(&scope, &target.path);
        let effective_target = crate::file_hover_preview::FileHoverTarget {
            path: target.path.clone(),
            range: if effective_dir { None } else { target.range },
            is_directory: effective_dir,
        };
        let cache_key = effective_target.cache_key(&scope);
        let Some(started_gen) = self.file_hover_preview.begin_load(cache_key.clone(), force) else {
            return;
        };

        let backend = self.backend_facade();
        let is_external_abs = Path::new(&effective_target.path).is_absolute()
            || vibex_ui::markdown::is_windows_drive_path(&effective_target.path);
        let local_candidate = if is_external_abs {
            Some(PathBuf::from(&effective_target.path))
        } else {
            workspace_root
                .as_deref()
                .map(|root| PathBuf::from(root).join(&effective_target.path))
        };

        if is_external_abs || backend.is_none() || workspace_id.is_none() {
            let local_path =
                local_candidate.unwrap_or_else(|| PathBuf::from(&effective_target.path));
            let runner = gpui_tokio::Tokio::spawn(cx, async move {
                crate::file_hover_preview::read_local_file_preview(&local_path)
            });
            cx.spawn(async move |weak: WeakEntity<Self>, cx| {
                let content = runner.await.unwrap_or_else(|err| {
                    crate::file_hover_preview::FileHoverPreviewContent::Error(err.to_string())
                });
                let _ = weak.update(cx, |this, cx| {
                    this.file_hover_preview
                        .finish_load(&cache_key, started_gen, Some(content));
                    this.file_hover_preview.notify_active_hover_card(cx);
                    cx.notify();
                });
            })
            .detach();
            return;
        }

        let backend = backend.unwrap();
        let workspace_id_for_retry = workspace_id.clone();
        let workspace_root_for_retry = workspace_root.clone();
        let workspace_id = workspace_id.unwrap();
        let rel_path = effective_target.path.clone();
        let scope_for_dir = scope.clone();
        let retry_target = effective_target.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            if effective_dir {
                let request = vibex_core::FileTreeRequest {
                    workspace_id,
                    path: (!rel_path.is_empty()).then_some(rel_path.clone()),
                    max_depth: Some(1),
                    include_hidden: true,
                };
                match backend.file().file_tree(request).await {
                    Ok(entries) => Ok(
                        crate::file_hover_preview::FileHoverPreviewContent::from_tree_entries(
                            &rel_path, entries,
                        ),
                    ),
                    Err(err) if err.code == "file_path_missing" => {
                        Ok(crate::file_hover_preview::FileHoverPreviewContent::Missing)
                    }
                    Err(err) => Ok(crate::file_hover_preview::FileHoverPreviewContent::Error(
                        err.message,
                    )),
                }
            } else {
                let request = vibex_core::FileReadRequest {
                    workspace_id,
                    path: rel_path.clone(),
                    max_bytes: Some(crate::file_hover_preview::FILE_HOVER_MAX_READ_BYTES),
                    encoding_override: None,
                };
                match backend.file().read_file(request).await {
                    Ok(response) => Ok(
                        crate::file_hover_preview::FileHoverPreviewContent::from_read_response(
                            response,
                            local_candidate,
                        ),
                    ),
                    Err(err) if err.code == "file_path_missing" => {
                        Ok(crate::file_hover_preview::FileHoverPreviewContent::Missing)
                    }
                    Err(err)
                        if err.code == "file_path_not_file"
                            || err.code.contains("directory")
                            || err.message.to_ascii_lowercase().contains("directory") =>
                    {
                        Err(true)
                    }
                    Err(err) => Ok(crate::file_hover_preview::FileHoverPreviewContent::Error(
                        err.message,
                    )),
                }
            }
        });

        cx.spawn(async move |weak: WeakEntity<Self>, cx| {
            let outcome = runner.await;
            let _ = weak.update(cx, |this, cx| match outcome {
                Ok(Ok(content)) => {
                    this.file_hover_preview
                        .finish_load(&cache_key, started_gen, Some(content));
                    this.file_hover_preview.notify_active_hover_card(cx);
                    cx.notify();
                }
                Ok(Err(true)) => {
                    this.file_hover_preview
                        .finish_load(&cache_key, started_gen, None);
                    this.file_hover_preview
                        .mark_detected_directory(&scope_for_dir, &retry_target.path);
                    this.request_file_hover_preview(
                        crate::file_hover_preview::FileHoverTarget {
                            path: retry_target.path,
                            range: None,
                            is_directory: true,
                        },
                        workspace_id_for_retry,
                        workspace_root_for_retry,
                        false,
                        cx,
                    );
                }
                Err(err) => {
                    this.file_hover_preview.finish_load(
                        &cache_key,
                        started_gen,
                        Some(crate::file_hover_preview::FileHoverPreviewContent::Error(
                            err.to_string(),
                        )),
                    );
                    this.file_hover_preview.notify_active_hover_card(cx);
                    cx.notify();
                }
                Ok(Err(false)) => {
                    this.file_hover_preview
                        .finish_load(&cache_key, started_gen, None);
                    this.file_hover_preview.notify_active_hover_card(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(in crate::app) fn reply_card_markdown_plugin(
        &self,
        entity: WeakEntity<Self>,
        streaming: bool,
    ) -> crate::reply_cards::ReplyCardMarkdownPlugin {
        let session_scope = self
            .view_session_id
            .as_ref()
            .map(|id| id.as_str().to_string())
            .unwrap_or_else(|| "session".to_string());
        let mode = self.ui_state.session.intelligent_ui_mode;
        let locale = self.resolved_locale();

        let read_wb = entity.clone();
        let mutate_wb = entity.clone();
        let send_wb = entity.clone();
        let file_wb = entity.clone();
        let link_wb = entity.clone();
        let quote_wb = entity.clone();
        let find_wb = entity;
        let target_session_id = if self.child_agent_render_session.is_none() {
            self.timeline.session_id.clone()
        } else {
            None
        };
        let selection_store = self.reply_card_selection_store.downgrade();

        let callbacks = crate::reply_cards::ReplyCardCallbacks {
            selection_store: Some(selection_store),
            read_memory: Arc::new(move |key, cx| {
                read_wb
                    .read_with(cx, |this, _| this.reply_cards.get(key))
                    .unwrap_or_default()
            }),
            mutate_memory: Arc::new(move |key, mutate, cx| {
                let _ = mutate_wb.update(cx, |this, cx| {
                    this.reply_cards.update(&key, mutate);
                    cx.notify();
                });
            }),
            send_reply: Arc::new(move |text, window, cx| {
                let _ = send_wb.update(cx, |this, cx| {
                    this.send_inline_reply_card_message(text, window, cx);
                });
            }),
            open_file: Arc::new(move |path, window, cx| {
                let _ = file_wb.update(cx, |this, cx| {
                    let (clean, range) =
                        vibex_ui::file_preview::parse_file_target_with_range(&path);
                    let decoded = vibex_ui::markdown::normalize_local_file_path(&clean);
                    let workspace_root = this
                        .view_session()
                        .map(|session| session.workspace_root.as_str());
                    let resolved =
                        vibex_ui::file_preview::strip_workspace_root(&decoded, workspace_root)
                            .unwrap_or(decoded);
                    if !resolved.is_empty() {
                        this.open_code_file_at_line(
                            resolved,
                            range.map(|r| r.start as u32),
                            window,
                            cx,
                        );
                    }
                });
            }),
            open_link: Arc::new(move |url, window, cx| {
                let _ = link_wb.update(cx, |this, cx| {
                    this.open_markdown_link(&url, "", window, cx);
                });
            }),
            quote_in_composer: Arc::new(move |text, window, cx| {
                let session_id = target_session_id.clone();
                let _ = quote_wb.update(cx, |this, cx| {
                    this.with_session_view_for_render(session_id.as_ref(), |this| {
                        this.quote_in_composer(&text, window, cx);
                    });
                });
            }),
            find_in_conversation: Arc::new(move |query, window, cx| {
                let _ = find_wb.update(cx, |this, cx| {
                    this.open_conversation_find_with_query(Some(query), window, cx);
                });
            }),
        };

        crate::reply_cards::ReplyCardMarkdownPlugin::new(
            session_scope,
            mode,
            streaming,
            locale,
            Some(callbacks),
        )
    }

    pub(in crate::app) fn send_inline_reply_card_message(
        &mut self,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        let Some(session_id) = self.view_session_id.clone() else {
            return;
        };
        let Some(selection) = self.view_runtime_selection() else {
            return;
        };
        self.composer_queue_serial = self.composer_queue_serial.saturating_add(1).max(1);
        let message = ComposerQueueMessage {
            id: self.composer_queue_serial,
            session_id,
            desired_runtime: selection,
            text: trimmed.to_string(),
            attachments: Vec::new(),
            command_invocation: None,
            scheduled_at_ms: None,
            mentions: Vec::new(),
            dispatch_key: mint_composer_queue_dispatch_key(),
        };
        self.dispatch_composer_message(
            message,
            ComposerQueueDispatchBehavior::ExplicitSend,
            window,
            cx,
        );
        self.composer_queue_changed();
    }

    pub(in crate::app) fn inline_token_markdown_plugin(
        &self,
        entity: WeakEntity<Self>,
        attachment_kinds: Arc<BTreeMap<String, vibex_ui::inline_token::InlineTokenKind>>,
        on_attachment_activate: Option<inline_tokens::InlineAttachmentActivate>,
        cx: &App,
    ) -> inline_tokens::InlineTokenMarkdownPlugin {
        let known = Arc::new(self.known_inline_entities());
        let bot_avatars = self.bot_inline_avatars();
        let side_chat_parent_titles = self.side_chat_parent_titles_map();
        let locale = self.resolved_locale();
        let workspace_index = self.workspace_file_index(cx);
        let session_workspace_id = self
            .view_session()
            .map(|session| session.workspace_id.clone())
            .or_else(|| {
                self.code_workspace_file_index_snapshot
                    .borrow()
                    .workspace_id
                    .clone()
            });
        let session_workspace_root = workspace_index.workspace_root.clone();
        let hover_enabled = self.ui_state.session.file_hover_preview_enabled;

        let open_entity = entity.clone();
        let render_entity = entity.clone();
        let open_ws_id = session_workspace_id.clone();
        let open_ws_root = session_workspace_root.clone();
        let render_ws_id = session_workspace_id;
        let render_ws_root = session_workspace_root;
        let file_hover = Some(inline_tokens::FileHoverProvider {
            enabled: hover_enabled,
            workspace_index,
            on_hover_open: Arc::new(move |target, cx| {
                let ws_id = open_ws_id.clone();
                let ws_root = open_ws_root.clone();
                let _ = open_entity.update(cx, |this, cx| {
                    this.request_file_hover_preview(target, ws_id, ws_root, false, cx);
                });
            }),
            render_preview: Arc::new(move |target, hover_card, window, cx| {
                let target_for_retry = target.clone();
                let open_wb = render_entity.clone();
                let retry_wb = render_entity.clone();
                let scope_ws_id = render_ws_id.clone();
                let scope_ws_root = render_ws_root.clone();
                let retry_ws_id = render_ws_id.clone();
                let retry_ws_root = render_ws_root.clone();
                render_entity
                    .update(cx, |this, cx| {
                        this.file_hover_preview.set_active_hover_card(hover_card);
                        let scope = this.file_hover_workspace_scope_for(
                            scope_ws_id.as_ref(),
                            scope_ws_root.as_deref(),
                            cx,
                        );
                        let locale = this.resolved_locale();
                        crate::file_hover_preview::render_file_hover_preview_card(
                            &target,
                            &scope,
                            locale,
                            &mut this.file_hover_preview,
                            crate::file_hover_preview::FileHoverPreviewCallbacks {
                                on_open_file: Arc::new(move |path, line, window, cx| {
                                    let _ = open_wb.update(cx, |this, cx| {
                                        this.open_code_file_at_line(path, line, window, cx);
                                    });
                                }),
                                on_retry: Arc::new(move |cx| {
                                    let retry_target = target_for_retry.clone();
                                    let ws_id = retry_ws_id.clone();
                                    let ws_root = retry_ws_root.clone();
                                    let _ = retry_wb.update(cx, |this, cx| {
                                        this.request_file_hover_preview(
                                            retry_target,
                                            ws_id,
                                            ws_root,
                                            true,
                                            cx,
                                        );
                                    });
                                }),
                            },
                            window,
                            cx,
                        )
                    })
                    .unwrap_or_else(|_| Empty.into_any_element())
            }),
        });

        let on_activate: inline_tokens::InlineTokenActivate = Arc::new(move |token, window, cx| {
            let _ = entity.update(cx, |this, cx| {
                this.activate_inline_token(token, window, cx);
            });
        });
        inline_tokens::InlineTokenMarkdownPlugin::new(
            known,
            bot_avatars,
            side_chat_parent_titles,
            attachment_kinds,
            file_hover,
            locale,
            on_activate,
            on_attachment_activate,
        )
    }

    pub(in crate::app) fn annotate_session_markdown_source(
        &mut self,
        cache_key: &str,
        raw_source: &str,
        sequence: i64,
        streaming: bool,
    ) -> Arc<str> {
        let known = self.known_inline_entities();
        let annotated =
            vibex_ui::inline_token::annotate_markdown_inline_tokens(raw_source, &known, streaming);
        let (source, _) = timeline_markdown_source_snapshot(
            &mut self.timeline_markdown_sources,
            cache_key,
            annotated.as_ref(),
            sequence,
            streaming,
            Instant::now(),
            false,
        );
        source
    }

    pub(in crate::app) fn activate_inline_token(
        &mut self,
        token: vibex_ui::inline_token::InlineToken,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use vibex_ui::inline_token::InlineTokenKind;
        match token.kind {
            InlineTokenKind::Image => {
                let target = token.target.trim();
                let workspace_root = self
                    .view_session()
                    .map(|session| session.workspace_root.clone());
                if let Some(root) = workspace_root.as_deref()
                    && let Some(relative) = agent_file_operation_preview_path(target, Some(root))
                {
                    let full = PathBuf::from(root).join(&relative);
                    if full.is_file() {
                        self.open_session_image_preview(full, token.label, window, cx);
                        return;
                    }
                }
                if let Some(local) = agent_file_operation_platform_path(target)
                    && local.is_file()
                {
                    self.open_session_image_preview(local, token.label, window, cx);
                    return;
                }
                // Match an image attachment in the current timeline by label or index.
                let label_clean = token.label.trim();
                let matching_attachment = self.timeline.items.iter().rev().find_map(|item| {
                    let vibex_core::TimelinePayload::UserMessage(message) = &item.payload else {
                        return None;
                    };
                    message.attachments.iter().find(|attachment| {
                        vibex_ui::inline_token::attachment_is_image(attachment)
                            && (attachment.label.trim() == label_clean
                                || attachment.uri.as_deref() == Some(target))
                    })
                });
                if let Some(attachment) = matching_attachment.cloned() {
                    self.open_message_attachment_preview(attachment, window, cx);
                }
            }
            InlineTokenKind::File => {
                let target = token.target.trim();
                if target.is_empty() {
                    return;
                }
                let (path_only, line_range) =
                    vibex_ui::file_preview::parse_file_target_with_range(target);
                let line = line_range.map(|range| range.start as u32);
                if self.composer_attachment_workspace_root().is_some() {
                    let workspace_root = self
                        .view_session()
                        .map(|session| session.workspace_root.as_str());
                    if let Some(preview) =
                        agent_file_operation_preview_path(&path_only, workspace_root)
                    {
                        self.open_code_file_at_line(preview, line, window, cx);
                        return;
                    }
                }
                if line.is_some() {
                    let normalized = if vibex_ui::markdown::is_file_url(&path_only) {
                        vibex_ui::markdown::normalize_local_file_path(&path_only)
                    } else {
                        path_only
                    };
                    if !normalized.is_empty() {
                        self.open_code_file_at_line(normalized, line, window, cx);
                    }
                    return;
                }
                self.open_markdown_link(target, "", window, cx);
            }
            InlineTokenKind::Session => {
                let target = token.target.trim();
                let session_id = target
                    .strip_prefix("vibex://session/")
                    .and_then(|id| VibexSessionId::parse(id.trim()).ok())
                    .or_else(|| {
                        vibex_core::VibexUseRef::parse(target)
                            .and_then(|reference| reference.session_id())
                    })
                    .or_else(|| {
                        let name = token.label.trim_start_matches('@').trim();
                        self.sessions
                            .iter()
                            .find(|session| {
                                !self.is_bot_session_record(session) && session.title.trim() == name
                            })
                            .map(|session| session.id.clone())
                            .or_else(|| {
                                let side_id = self.selected_session_side_chat_id()?;
                                let side_title = self
                                    .side_chat_sessions_by_id
                                    .get(&side_id)
                                    .map(|session| session.title.trim())
                                    .unwrap_or("侧聊");
                                let matches_side_chat = side_title == name
                                    || vibex_ui::inline_token::split_side_chat_mention_label(name)
                                        .is_some();
                                matches_side_chat
                                    .then(|| VibexSessionId::parse(side_id).ok())
                                    .flatten()
                            })
                    });
                if let Some(session_id) = session_id
                    && !self.is_bot_session(&session_id)
                {
                    let label_is_side_chat =
                        vibex_ui::inline_token::split_side_chat_mention_label(&token.label)
                            .is_some();
                    let unknown_outside_sidebar = self.sessions.iter().all(|s| s.id != session_id)
                        && !self.delegated_sessions.contains_key(session_id.as_str());
                    if self.is_side_chat_session_id(session_id.as_str())
                        || (label_is_side_chat && unknown_outside_sidebar)
                    {
                        self.open_existing_side_chat_from_reference(session_id, cx);
                    } else {
                        self.select_session(session_id, cx);
                    }
                }
            }
            InlineTokenKind::Bot => {
                let target = token.target.trim();
                let raw_id = target.strip_prefix("vibex://bot/").map(str::trim);
                let name = token.label.trim_start_matches('@').trim();
                let bot_id = self
                    .bot_shell
                    .bots
                    .iter()
                    .find(|bot| {
                        raw_id.is_some_and(|id| bot.id.as_str() == id) || bot.name.trim() == name
                    })
                    .map(|bot| bot.id.clone());
                if let Some(bot_id) = bot_id {
                    self.select_bot_by_id(bot_id, cx);
                }
            }
            InlineTokenKind::Agent => {
                let target = token.target.trim();
                if let Some(session_id) = target
                    .strip_prefix("vibex://session/")
                    .and_then(|id| VibexSessionId::parse(id.trim()).ok())
                {
                    self.select_session(session_id, cx);
                    return;
                }
                let mention_text = if token.raw.starts_with('@') {
                    token.raw
                } else {
                    format!("@{}", token.label.trim_start_matches('@').trim())
                };
                self.insert_composer_text_reference(mention_text, true, window, cx);
            }
            InlineTokenKind::UiSurface => {
                let surface_id = token
                    .target
                    .trim()
                    .strip_prefix("vibex://ui/")
                    .or_else(|| token.target.trim().strip_prefix("vibex://ui-surface/"))
                    .unwrap_or(token.target.trim());
                if !surface_id.is_empty() {
                    self.reveal_ui_surface_in_timeline(surface_id, cx);
                }
            }
            InlineTokenKind::Task => {
                let target = token.target.trim();
                if let Some(session_id) = target
                    .strip_prefix("vibex://session/")
                    .and_then(|id| VibexSessionId::parse(id.trim()).ok())
                {
                    self.select_session(session_id, cx);
                }
            }
            InlineTokenKind::Command | InlineTokenKind::Skill => {
                let insertion = if !token.raw.trim().is_empty() {
                    token.raw
                } else {
                    token.label
                };
                self.insert_composer_text_reference(insertion, true, window, cx);
            }
            InlineTokenKind::Paste => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(token.raw));
            }
        }
    }

    /// Opens the right rail's Files tree on a transcript image and selects it.
    ///
    /// The rail is the workbench's own surface, so the reveal runs on the
    /// workbench entity rather than on a copy of its state here: only it owns
    /// the loaded tree and the chain of directories a nested path needs opened
    /// before the file can be selected.
    pub(in crate::app) fn reveal_session_image_in_files(
        &mut self,
        relative_path: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The tree can only select a row it has, and it only has rows for a
        // workspace whose files are on this machine.
        let Some(workspace_root) = self
            .view_session()
            .map(|session| PathBuf::from(session.workspace_root.trim()))
        else {
            return;
        };
        if !workspace_root.is_dir() {
            return;
        }
        self.reveal_file_in_right_rail(cx);
        self.code_workbench.update(cx, |workbench, cx| {
            workbench.reveal_file_in_right_rail(relative_path.to_string(), cx);
        });
    }

    pub(in crate::app) fn toggle_attachment_editor(&mut self, cx: &mut Context<Self>) {
        let Some(preview) = self.attachment_image_preview.as_ref() else {
            return;
        };
        if !preview.editable {
            return;
        }
        if preview.editing {
            let Some(session) = preview.edit_session.as_ref() else {
                return;
            };
            let changed = preview
                .edit_buffer
                .as_deref()
                .is_none_or(|confirmed| confirmed != session.current());
            if !changed {
                if let Some(preview) = self.attachment_image_preview.as_mut() {
                    preview.edit_session = None;
                    preview.editing = false;
                    preview.edit_drag = None;
                    preview.edit_drag_base = None;
                    preview.drag = None;
                    preview.clear_rendered();
                }
                cx.notify();
                return;
            }
            let buffer = session.current_clone();
            if !self.commit_attachment_editor_buffer(buffer, cx) {
                return;
            }
        } else {
            let Some(buffer) = preview.edit_buffer.as_deref().cloned() else {
                return;
            };
            if let Some(preview) = self.attachment_image_preview.as_mut() {
                preview.edit_session = Some(Arc::new(ImageEditSession::new(buffer)));
                preview.editing = true;
                preview.edit_drag = None;
                preview.edit_drag_base = None;
                preview.drag = None;
                preview.clear_rendered();
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn cancel_attachment_editor(&mut self, cx: &mut Context<Self>) {
        let viewport_width = self.last_visibility.layout.viewport_width as f32;
        let viewport_height = self.last_visibility.layout.viewport_height as f32;
        let Some(preview) = self.attachment_image_preview.as_mut() else {
            return;
        };
        if !preview.editing {
            return;
        }
        preview.edit_session = None;
        preview.intrinsic_size = preview
            .edit_buffer
            .as_deref()
            .map(|image| image.dimensions());
        preview.editing = false;
        preview.edit_drag = None;
        preview.edit_drag_base = None;
        preview.drag = None;
        preview.clear_rendered();
        let layout = attachment_image_preview_layout(
            preview.intrinsic_size,
            preview.zoom,
            viewport_width,
            viewport_height,
        );
        (preview.pan_x, preview.pan_y) = layout.clamp_pan(preview.pan_x, preview.pan_y);
        cx.notify();
    }

    /// Bring the uploaded working image up to date with the session.
    ///
    /// This runs once per frame from the preview's own render, not once per
    /// pointer sample: a mouse can report several moves inside one frame, and
    /// each rebuild is a full-size BGRA copy plus a full texture upload.
    ///
    /// The editor used to go through an encode/decode pair instead — PNG out,
    /// async decode back — on every sample, on the UI thread. That is the
    /// freeze the reader sees while drawing on a large screenshot, and it is
    /// also why the picture disappeared under the cursor: each sample handed
    /// the element a *new* image id whose pixels were decoded asynchronously,
    /// so for the frames in between the `img()` element had nothing to paint.
    /// A [`RenderImage`] is uploaded synchronously by the next paint, so the
    /// element always has the pixels for the frame being drawn.
    pub(in crate::app) fn sync_attachment_editor_texture(&mut self) {
        let viewport_width = self.last_visibility.layout.viewport_width as f32;
        let viewport_height = self.last_visibility.layout.viewport_height as f32;
        let Some(preview) = self.attachment_image_preview.as_mut() else {
            return;
        };
        let Some(session) = preview.edit_session.as_ref() else {
            return;
        };
        let revision = session.revision();
        if preview
            .rendered
            .as_ref()
            .is_some_and(|rendered| rendered.revision == revision)
        {
            return;
        }
        let (width, height) = session.current().dimensions();
        preview.replace_rendered(preview_render_image(session.current()), revision);
        preview.intrinsic_size = Some((width, height));
        let layout = attachment_image_preview_layout(
            preview.intrinsic_size,
            preview.zoom,
            viewport_width,
            viewport_height,
        );
        (preview.pan_x, preview.pan_y) = layout.clamp_pan(preview.pan_x, preview.pan_y);
    }

    pub(in crate::app) fn undo_attachment_edit(&mut self, cx: &mut Context<Self>) {
        let changed = self
            .attachment_image_preview
            .as_mut()
            .filter(|preview| preview.editing)
            .and_then(|preview| {
                preview.edit_drag = None;
                preview.edit_drag_base = None;
                preview
                    .edit_session
                    .as_mut()
                    .map(|session| Arc::make_mut(session).undo())
            })
            .unwrap_or(false);
        if changed {
            // The picture changed, so ask for a frame; the preview rebuilds the
            // texture at the start of it.
            cx.notify();
        }
    }

    pub(in crate::app) fn redo_attachment_edit(&mut self, cx: &mut Context<Self>) {
        let changed = self
            .attachment_image_preview
            .as_mut()
            .filter(|preview| preview.editing)
            .and_then(|preview| {
                preview.edit_drag = None;
                preview.edit_drag_base = None;
                preview
                    .edit_session
                    .as_mut()
                    .map(|session| Arc::make_mut(session).redo())
            })
            .unwrap_or(false);
        if changed {
            cx.notify();
        }
    }

    /// The undo/redo chords stay shared with the text input, so the image editor only claims them
    /// while the overlay is in editing mode and its caption field does not hold focus.
    pub(in crate::app) fn attachment_edit_shortcuts_active(
        &self,
        window: &Window,
        cx: &App,
    ) -> bool {
        self.attachment_image_preview
            .as_ref()
            .is_some_and(|preview| preview.editing)
            && !self
                .image_editor_text_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
    }

    pub(in crate::app) fn on_undo_image_edit(
        &mut self,
        _: &UndoImageEdit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.attachment_edit_shortcuts_active(window, cx) {
            cx.propagate();
            return;
        }
        self.undo_attachment_edit(cx);
    }

    pub(in crate::app) fn on_redo_image_edit(
        &mut self,
        _: &RedoImageEdit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.attachment_edit_shortcuts_active(window, cx) {
            cx.propagate();
            return;
        }
        self.redo_attachment_edit(cx);
    }

    pub(in crate::app) fn select_attachment_edit_tool(
        &mut self,
        tool: ImageEditTool,
        cx: &mut Context<Self>,
    ) {
        let Some(preview) = self.attachment_image_preview.as_mut() else {
            return;
        };
        if preview.editable && preview.editing {
            preview.tool = tool;
            preview.edit_drag = None;
            preview.edit_drag_base = None;
            cx.notify();
        }
    }

    pub(in crate::app) fn persist_attachment_editor_buffer(
        &self,
        bytes: &[u8],
    ) -> std::io::Result<PathBuf> {
        let Some(config) = self.config.as_ref() else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "isolated desktop home is unavailable",
            ));
        };
        let root = config.home_dir.join("composer-edits");
        fs::create_dir_all(&root)?;
        let digest = Sha256::digest(bytes);
        let digest = digest
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        let destination = root.join(format!("{digest}.png"));
        if !destination.exists() {
            fs::write(&destination, bytes)?;
        }
        Ok(destination)
    }

    pub(in crate::app) fn commit_attachment_editor_buffer(
        &mut self,
        buffer: image::RgbaImage,
        cx: &mut Context<Self>,
    ) -> bool {
        let Ok(bytes) = encode_editor_image(&buffer) else {
            self.agent_error = Some(
                locale::text(
                    "Edited image could not be encoded",
                    "编辑后的图片无法编码",
                    "編輯後的圖片無法編碼",
                )
                .to_string(),
            );
            cx.notify();
            return false;
        };
        let Ok(path) = self.persist_attachment_editor_buffer(&bytes) else {
            self.agent_error = Some(
                locale::text(
                    "Edited image could not be saved",
                    "编辑后的图片无法保存",
                    "編輯後的圖片無法儲存",
                )
                .to_string(),
            );
            cx.notify();
            return false;
        };
        let dimensions = buffer.dimensions();
        let viewport_width = self.last_visibility.layout.viewport_width as f32;
        let viewport_height = self.last_visibility.layout.viewport_height as f32;
        let (attachment_id, updated_attachment) = {
            let Some(preview) = self.attachment_image_preview.as_mut() else {
                return false;
            };
            if !preview.editable {
                return false;
            }
            preview.attachment.label = edited_attachment_file_name(&preview.attachment.label);
            preview.attachment.path = Some(path.to_string_lossy().into_owned());
            preview.attachment.mime_type = Some("image/png".to_string());
            preview.image_source = Arc::<Path>::from(path.clone().into_boxed_path());
            preview.edit_buffer = Some(Arc::new(buffer));
            preview.edit_session = None;
            preview.intrinsic_size = Some(dimensions);
            preview.editing = false;
            preview.edit_drag = None;
            preview.edit_drag_base = None;
            preview.drag = None;
            // The working texture already holds exactly the committed pixels,
            // so it stays on screen until the file-backed preview replaces it.
            // Clearing it here would blink the picture while GPUI reads and
            // decodes the PNG that was just written.
            let layout = attachment_image_preview_layout(
                preview.intrinsic_size,
                preview.zoom,
                viewport_width,
                viewport_height,
            );
            (preview.pan_x, preview.pan_y) = layout.clamp_pan(preview.pan_x, preview.pan_y);
            (preview.attachment.id.clone(), preview.attachment.clone())
        };
        if let Some(attachment) = self
            .composer_attachments
            .iter_mut()
            .find(|attachment| attachment.attachment.id == attachment_id)
        {
            attachment.attachment = updated_attachment.clone();
        }
        if let Some(attachment) = self
            .new_session_attachments
            .iter_mut()
            .find(|attachment| attachment.attachment.id == attachment_id)
        {
            attachment.attachment = updated_attachment.clone();
        }
        if let Some(attachment) = self
            .composer_queue_edit_attachments
            .iter_mut()
            .find(|attachment| attachment.attachment.id == attachment_id)
        {
            attachment.attachment = updated_attachment;
        }
        // Editing an image changes the draft without touching its text, so the
        // store is updated here rather than waiting for a change event.
        self.remember_composer_draft(cx);
        cx.notify();
        true
    }

    pub(in crate::app) fn begin_attachment_edit_gesture(
        &mut self,
        pointer_x: f32,
        pointer_y: f32,
        cx: &mut Context<Self>,
    ) {
        let viewport_width = self.last_visibility.layout.viewport_width as f32;
        let viewport_height = self.last_visibility.layout.viewport_height as f32;
        // The text tool is applied once on press; it never takes part in the
        // drag. Reading the caption before touching the preview keeps the two
        // borrows separate.
        let caption = {
            let input = self.image_editor_text_input.read(cx);
            let text = input.value().trim().to_string();
            (!text.is_empty()).then_some(text)
        };
        let Some(preview) = self.attachment_image_preview.as_mut() else {
            return;
        };
        if !preview.editable || !preview.editing {
            return;
        }
        let Some(point) = attachment_preview_point(
            preview,
            viewport_width,
            viewport_height,
            pointer_x,
            pointer_y,
        ) else {
            return;
        };
        if preview.tool == ImageEditTool::Text {
            let Some(text) = caption else {
                return;
            };
            let Some(session) = preview.edit_session.as_mut() else {
                return;
            };
            let session = Arc::make_mut(session);
            let mut buffer = session.current_clone();
            apply_text(&mut buffer, point, &text);
            if session.commit(buffer) {
                cx.notify();
            }
            return;
        }
        preview.edit_drag = Some(AttachmentImageEditDragState {
            start_x: point.0,
            start_y: point.1,
            current_x: point.0,
            current_y: point.1,
        });
        // Crop re-reads the pixels when the pointer is released, so it needs no
        // baseline. Every other tool does: a shape is redrawn over the picture
        // the gesture started from, and a stroke is committed against it. The
        // snapshot is one copy per gesture — the per-move copies that used to
        // happen along with it are gone.
        preview.edit_drag_base = (preview.tool != ImageEditTool::Crop)
            .then(|| {
                preview
                    .edit_session
                    .as_ref()
                    .map(|session| Arc::new(session.current_clone()))
            })
            .flatten();
        preview.drag = None;
        cx.notify();
    }

    pub(in crate::app) fn update_attachment_edit_gesture(
        &mut self,
        pointer_x: f32,
        pointer_y: f32,
        cx: &mut Context<Self>,
    ) {
        let viewport_width = self.last_visibility.layout.viewport_width as f32;
        let viewport_height = self.last_visibility.layout.viewport_height as f32;
        let Some(preview) = self.attachment_image_preview.as_mut() else {
            return;
        };
        let Some(gesture) = preview.edit_drag else {
            return;
        };
        let Some(mut point) = attachment_preview_point(
            preview,
            viewport_width,
            viewport_height,
            pointer_x,
            pointer_y,
        ) else {
            return;
        };
        if let Some(size) = preview.intrinsic_size {
            point.0 = point.0.min(size.0.saturating_sub(1));
            point.1 = point.1.min(size.1.saturating_sub(1));
        }
        if point == (gesture.current_x, gesture.current_y) {
            return;
        }
        preview.edit_drag = Some(AttachmentImageEditDragState {
            current_x: point.0,
            current_y: point.1,
            ..gesture
        });
        let tool = preview.tool;
        // Borrow the baseline before taking the session, so the two fields stay
        // independent.
        let base = preview.edit_drag_base.clone();
        let Some(session) = preview.edit_session.as_mut() else {
            return;
        };
        let session = Arc::make_mut(session);
        match tool {
            // A stroke only grows: every sample extends the last one in place.
            // Copying the whole picture here is what made a slow drag on a 4K
            // screenshot feel like a freeze.
            ImageEditTool::Brush => session.preview_in_place(|image| {
                apply_brush(image, (gesture.current_x, gesture.current_y), point)
            }),
            ImageEditTool::Mosaic => session.preview_in_place(|image| {
                apply_mosaic(image, (gesture.current_x, gesture.current_y), point)
            }),
            // A shape follows the pointer as a whole, so it is redrawn over the
            // picture the gesture started from.
            ImageEditTool::Rectangle | ImageEditTool::Circle | ImageEditTool::Arrow => {
                let Some(base) = base else {
                    return;
                };
                session.preview_over(&base, |image| match tool {
                    ImageEditTool::Rectangle => {
                        apply_rectangle(image, (gesture.start_x, gesture.start_y), point)
                    }
                    ImageEditTool::Circle => {
                        apply_circle(image, (gesture.start_x, gesture.start_y), point)
                    }
                    _ => apply_arrow(image, (gesture.start_x, gesture.start_y), point),
                });
            }
            ImageEditTool::Crop | ImageEditTool::Text => return,
        }
        cx.notify();
    }

    pub(in crate::app) fn finish_attachment_edit_gesture(&mut self, cx: &mut Context<Self>) {
        let Some(preview) = self.attachment_image_preview.as_mut() else {
            return;
        };
        let Some(gesture) = preview.edit_drag else {
            return;
        };
        let base = preview.edit_drag_base.take();
        preview.edit_drag = None;
        let tool = preview.tool;
        let Some(session) = preview.edit_session.as_mut() else {
            return;
        };
        let session = Arc::make_mut(session);
        if tool == ImageEditTool::Crop {
            if let Some(cropped) = apply_crop(
                session.current(),
                (gesture.start_x, gesture.start_y),
                (gesture.current_x, gesture.current_y),
            ) {
                session.commit(cropped);
            }
        } else if let Some(base) = base {
            // The pixels are already what the gesture drew, so this only records
            // the history step; no new texture is needed. Moving the snapshot
            // into history (rather than cloning it) keeps a gesture from paying
            // for a second full-size copy on release.
            let base = Arc::try_unwrap(base).unwrap_or_else(|base| (*base).clone());
            session.commit_gesture(base);
        }
        cx.notify();
    }

    /// Release the working textures the editor replaced on the last frame.
    ///
    /// The editor hands over its retired `RenderImage`s instead of dropping
    /// them, because a sprite-atlas tile can only be removed with a
    /// `&mut Window` — and it must not be removed while the frame on screen is
    /// still drawing it. They are queued when replaced and released at the
    /// start of the next frame, so the atlas holds at most one working texture
    /// per editor.
    pub(in crate::app) fn release_preview_textures(&mut self, window: &mut Window) {
        for image in std::mem::take(&mut self.preview_texture_graveyard) {
            let _ = window.drop_image(image);
        }
        if let Some(preview) = self.attachment_image_preview.as_mut() {
            for image in preview.take_pending_textures() {
                let _ = window.drop_image(image);
            }
        }
    }

    pub(in crate::app) fn close_attachment_preview(&mut self, cx: &mut Context<Self>) {
        // Closing the overlay leaves no frame that draws the working texture, so
        // it can be released right away; the `Window` is requested on the next
        // frame because this handler does not own one.
        if let Some(mut preview) = self.attachment_image_preview.take() {
            self.preview_texture_graveyard
                .append(&mut preview.take_pending_textures());
            if let Some(rendered) = preview.rendered.take() {
                self.preview_texture_graveyard.push(rendered.render);
            }
            // Release the full-resolution preview asset from GPUI's unbounded
            // `loading_assets` cache so closing a 4K preview frees its RGBA
            // bitmap and lets the sprite atlas drop its tile on the next frame.
            gpui::ImageSource::Resource(gpui::Resource::Path(preview.image_source))
                .remove_asset(cx);
        }
        // The next frame's preview render drains the graveyard even while the
        // overlay is closed, so nothing is left holding an atlas entry.
        cx.notify();
    }

    pub(in crate::app) fn copy_attachment_preview_image(
        &mut self,
        source: &str,
        mime_type: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let result = (|| {
            let bytes = std::fs::read(source)?;
            if bytes.is_empty() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "image is empty",
                ));
            }
            let format = attachment_preview_image_format(std::path::Path::new(source), mime_type)
                .ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "image format is unsupported",
                )
            })?;
            Ok(Image::from_bytes(format, bytes))
        })();

        match result {
            Ok(image) => cx.write_to_clipboard(ClipboardItem::new_image(&image)),
            Err(error) => {
                self.agent_error = Some(format!("image copy failed: {error}"));
                cx.notify();
            }
        }
    }

    pub(in crate::app) fn set_attachment_preview_zoom(
        &mut self,
        zoom: f32,
        cx: &mut Context<Self>,
    ) {
        let viewport_width = self.last_visibility.layout.viewport_width as f32;
        let viewport_height = self.last_visibility.layout.viewport_height as f32;
        let Some(preview) = self.attachment_image_preview.as_mut() else {
            return;
        };
        preview.zoom = clamp_attachment_preview_zoom(zoom);
        let layout = attachment_image_preview_layout(
            preview.intrinsic_size,
            preview.zoom,
            viewport_width,
            viewport_height,
        );
        (preview.pan_x, preview.pan_y) = layout.clamp_pan(preview.pan_x, preview.pan_y);
        preview.drag = None;
        cx.notify();
    }

    pub(in crate::app) fn adjust_attachment_preview_zoom(
        &mut self,
        delta: f32,
        cx: &mut Context<Self>,
    ) {
        let Some(zoom) = self
            .attachment_image_preview
            .as_ref()
            .map(|preview| preview.zoom)
        else {
            return;
        };
        self.set_attachment_preview_zoom(zoom + delta, cx);
    }

    pub(in crate::app) fn begin_attachment_preview_drag(
        &mut self,
        pointer_x: f32,
        pointer_y: f32,
        cx: &mut Context<Self>,
    ) {
        let Some(preview) = self.attachment_image_preview.as_mut() else {
            return;
        };
        preview.drag = Some(AttachmentImagePreviewDragState {
            start_pointer_x: pointer_x,
            start_pointer_y: pointer_y,
            start_pan_x: preview.pan_x,
            start_pan_y: preview.pan_y,
        });
        cx.notify();
    }

    pub(in crate::app) fn update_attachment_preview_drag(
        &mut self,
        pointer_x: f32,
        pointer_y: f32,
        cx: &mut Context<Self>,
    ) {
        let viewport_width = self.last_visibility.layout.viewport_width as f32;
        let viewport_height = self.last_visibility.layout.viewport_height as f32;
        let Some(preview) = self.attachment_image_preview.as_mut() else {
            return;
        };
        let Some(drag) = preview.drag else {
            return;
        };
        let layout = attachment_image_preview_layout(
            preview.intrinsic_size,
            preview.zoom,
            viewport_width,
            viewport_height,
        );
        let requested_x = drag.start_pan_x + pointer_x - drag.start_pointer_x;
        let requested_y = drag.start_pan_y + pointer_y - drag.start_pointer_y;
        let (pan_x, pan_y) = layout.clamp_pan(requested_x, requested_y);
        if preview.pan_x != pan_x || preview.pan_y != pan_y {
            preview.pan_x = pan_x;
            preview.pan_y = pan_y;
            cx.notify();
        }
    }

    pub(in crate::app) fn finish_attachment_preview_drag(&mut self, cx: &mut Context<Self>) {
        let Some(preview) = self.attachment_image_preview.as_mut() else {
            return;
        };
        if preview.drag.take().is_some() {
            cx.notify();
        }
    }

    pub(in crate::app) fn sync_terminal_sessions(
        &mut self,
        terminals: Vec<TerminalSession>,
        cx: &mut Context<Self>,
    ) -> bool {
        let (composer_terminals, workbench_terminals) =
            partition_terminal_sessions(terminals, &self.ui_state.composer.terminal_ids);
        let composer_ids = composer_terminals
            .iter()
            .map(|terminal| terminal.id.as_str().to_string())
            .collect::<Vec<_>>();
        let previous_order = self.ui_state.terminal.tab_order.clone();
        complete_string_order(&mut self.ui_state.terminal.tab_order, composer_ids);
        let composer_terminals =
            order_terminal_sessions(composer_terminals, &self.ui_state.terminal.tab_order);
        let previous_selection = self.selected_composer_terminal_id.clone();
        if self
            .selected_composer_terminal_id
            .as_ref()
            .is_some_and(|selected| {
                !composer_terminals
                    .iter()
                    .any(|terminal| &terminal.id == selected)
            })
        {
            self.selected_composer_terminal_id = composer_terminals
                .first()
                .map(|terminal| terminal.id.clone());
        } else if self.selected_composer_terminal_id.is_none() {
            self.selected_composer_terminal_id = composer_terminals
                .first()
                .map(|terminal| terminal.id.clone());
        }
        let composer_changed = self.view.composer_terminals != composer_terminals;
        self.view.composer_terminals = composer_terminals;
        let ordered_composer_ids = self
            .view
            .composer_terminals
            .iter()
            .map(|terminal| terminal.id.as_str().to_string())
            .collect::<Vec<_>>();
        let preferred_active_id = self
            .view
            .selected_composer_terminal_id
            .as_ref()
            .map(|id| id.as_str().to_string());
        self.view
            .composer_terminal_split
            .sync_terminals(&ordered_composer_ids, preferred_active_id.as_deref());
        let live_terminals = &self.view.composer_terminals;
        self.view
            .composer_terminal_surfaces
            .retain(|terminal_id, _| {
                live_terminals
                    .iter()
                    .any(|terminal| terminal.id.as_str() == terminal_id)
            });
        self.sync_composer_terminal_surface_activity(cx);
        if self.ui_state.terminal.tab_order != previous_order {
            self.queue_ui_state();
        }
        let workbench_changed = if self.new_session_open {
            false
        } else {
            self.code_workbench.update(cx, |workbench, cx| {
                workbench.sync_terminals(workbench_terminals, cx)
            })
        };
        composer_changed
            || self.selected_composer_terminal_id != previous_selection
            || self.ui_state.terminal.tab_order != previous_order
            || workbench_changed
    }

    pub(in crate::app) fn sync_composer_terminal_order_from_split(&mut self) {
        let ordered_ids = self.composer_terminal_split.ordered_terminal_ids();
        if ordered_ids.is_empty() {
            return;
        }
        let previous = self.ui_state.terminal.tab_order.clone();
        self.ui_state.terminal.tab_order = ordered_ids;
        self.composer_terminals = order_terminal_sessions(
            std::mem::take(&mut self.composer_terminals),
            &self.ui_state.terminal.tab_order,
        );
        if self.ui_state.terminal.tab_order != previous {
            self.queue_ui_state();
        }
    }

    pub(in crate::app) fn clear_composer_terminal_drag_state(&mut self) {
        self.composer_terminal_dragging = false;
        self.composer_terminal_drop_target = None;
        self.composer_terminal_pane_drop_target = None;
    }

    pub(in crate::app) fn focus_composer_terminal_pane(
        &mut self,
        pane_id: &str,
        cx: &mut Context<Self>,
    ) {
        let active_id = self.composer_terminal_split.focus_pane(pane_id);
        let mut changed = false;
        if let Some(active_id) = active_id
            && let Some(terminal_id) = self
                .composer_terminals
                .iter()
                .find(|terminal| terminal.id.as_str() == active_id)
                .map(|terminal| terminal.id.clone())
            && self.selected_composer_terminal_id.as_ref() != Some(&terminal_id)
        {
            self.selected_composer_terminal_id = Some(terminal_id);
            changed = true;
        }
        self.sync_composer_terminal_surface_activity(cx);
        if changed {
            cx.notify();
        }
    }

    pub(in crate::app) fn ensure_visible_composer_terminal_surfaces(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let visible_ids = self.composer_terminal_split.visible_active_terminal_ids();
        let terminals = self
            .composer_terminals
            .iter()
            .filter(|terminal| visible_ids.contains(terminal.id.as_str()))
            .cloned()
            .collect::<Vec<_>>();
        for terminal in terminals {
            if !self
                .composer_terminal_surfaces
                .contains_key(terminal.id.as_str())
            {
                let _ = self.ensure_composer_terminal_surface(terminal, window, cx);
            }
        }
    }

    pub(in crate::app) fn move_composer_terminal_relative_in_pane(
        &mut self,
        moving_id: &str,
        target_pane_id: &str,
        target_terminal_id: &str,
        after: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_composer_terminal_drag_state();
        if self.composer_terminal_split.move_terminal_relative_in_pane(
            moving_id,
            target_pane_id,
            target_terminal_id,
            after,
        ) {
            if let Some(terminal_id) = self
                .composer_terminals
                .iter()
                .find(|terminal| terminal.id.as_str() == moving_id)
                .map(|terminal| terminal.id.clone())
            {
                self.selected_composer_terminal_id = Some(terminal_id);
            }
            self.sync_composer_terminal_order_from_split();
            self.ensure_visible_composer_terminal_surfaces(window, cx);
            if let Some(surface) = self.composer_terminal_surfaces.get(moving_id).cloned() {
                surface.update(cx, |surface, cx| surface.focus_input(window, cx));
            }
            self.sync_composer_terminal_surface_activity(cx);
        }
        cx.notify();
    }

    pub(in crate::app) fn move_composer_terminal_to_pane(
        &mut self,
        terminal_id: &str,
        target_pane_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_composer_terminal_drag_state();
        if self
            .composer_terminal_split
            .move_terminal_to_pane(terminal_id, target_pane_id)
        {
            if let Some(id) = self
                .composer_terminals
                .iter()
                .find(|terminal| terminal.id.as_str() == terminal_id)
                .map(|terminal| terminal.id.clone())
            {
                self.selected_composer_terminal_id = Some(id);
            }
            self.sync_composer_terminal_order_from_split();
            self.ensure_visible_composer_terminal_surfaces(window, cx);
            if let Some(surface) = self.composer_terminal_surfaces.get(terminal_id).cloned() {
                surface.update(cx, |surface, cx| surface.focus_input(window, cx));
            }
            self.sync_composer_terminal_surface_activity(cx);
        }
        cx.notify();
    }

    pub(in crate::app) fn split_composer_terminal_pane(
        &mut self,
        terminal_id: &str,
        target_pane_id: &str,
        position: PreviewSplitPosition,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_composer_terminal_drag_state();
        if self
            .composer_terminal_split
            .split_terminal(terminal_id, target_pane_id, position)
        {
            if let Some(id) = self
                .composer_terminals
                .iter()
                .find(|terminal| terminal.id.as_str() == terminal_id)
                .map(|terminal| terminal.id.clone())
            {
                self.selected_composer_terminal_id = Some(id);
            }
            self.sync_composer_terminal_order_from_split();
            self.ensure_visible_composer_terminal_surfaces(window, cx);
            if let Some(surface) = self.composer_terminal_surfaces.get(terminal_id).cloned() {
                surface.update(cx, |surface, cx| surface.focus_input(window, cx));
            }
            self.sync_composer_terminal_surface_activity(cx);
        }
        cx.notify();
    }

    pub(in crate::app) fn resize_composer_terminal_split(
        &mut self,
        split_id: &str,
        sizes: Vec<f32>,
        cx: &mut Context<Self>,
    ) {
        if self.composer_terminal_split.resize_split(split_id, sizes) {
            cx.notify();
        }
    }

    pub(in crate::app) fn create_composer_terminal_in_pane(
        &mut self,
        pane_id: Option<String>,
        window_handle: AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        self.pending_composer_terminal_pane_id = pane_id;
        self.create_composer_terminal(window_handle, cx);
    }

    /// Terminal transport for the current authority, owned by the workbench so
    /// every terminal view shares one set of remote pump tasks.
    pub(in crate::app) fn terminal_transport(
        &self,
        cx: &gpui::App,
    ) -> Option<crate::code_workbench::TerminalSurfaceTransport> {
        self.code_workbench.read(cx).terminal_surface_transport()
    }

    pub(in crate::app) fn ensure_composer_terminal_surface(
        &mut self,
        terminal: TerminalSession,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<TerminalSurface>> {
        let transport = self.terminal_transport(cx)?;
        let terminal_id = terminal.id.as_str().to_string();
        let workspace_root = self
            .selected_session()
            .filter(|session| session.workspace_id == terminal.workspace_id)
            .map(|session| std::path::PathBuf::from(&session.workspace_root))
            .unwrap_or_else(|| std::path::PathBuf::from(&terminal.cwd));
        let workbench = cx.entity().downgrade();
        let surface = self
            .composer_terminal_surfaces
            .entry(terminal_id)
            .or_insert_with(|| {
                cx.new(|cx| {
                    TerminalSurface::from_embedded_shared_session_with_transport(
                        transport.transport,
                        workspace_root,
                        terminal,
                        window,
                        cx,
                    )
                    .with_open_url_handler(move |url, window, cx| {
                        workbench
                            .update(cx, |this, cx| {
                                this.try_open_web_link_in_embedded_browser(url, window, cx)
                            })
                            .unwrap_or(false)
                    })
                })
            })
            .clone();
        self.sync_composer_terminal_surface_activity(cx);
        Some(surface)
    }

    pub(in crate::app) fn sync_composer_terminal_surface_activity(
        &mut self,
        cx: &mut Context<Self>,
    ) {
        let visible = self.ui_state.workbench.active_tab == "agent"
            && !self.new_session_open
            && self.composer_terminal_surface_visible();
        let mut desired = BTreeSet::new();
        if visible {
            let split_active = self.composer_terminal_split.visible_active_terminal_ids();
            if split_active.is_empty() {
                if let Some(selected) = self.selected_composer_terminal_id.as_ref()
                    && self
                        .composer_terminal_surfaces
                        .contains_key(selected.as_str())
                {
                    desired.insert(selected.as_str().to_string());
                }
            } else {
                for terminal_id in split_active {
                    if self.composer_terminal_surfaces.contains_key(&terminal_id) {
                        desired.insert(terminal_id);
                    }
                }
            }
        }
        if desired == self.active_composer_terminal_surface_ids {
            return;
        }

        for active_id in self
            .active_composer_terminal_surface_ids
            .difference(&desired)
        {
            if let Some(surface) = self.composer_terminal_surfaces.get(active_id) {
                surface.update(cx, |surface, cx| surface.set_active(false, cx));
            }
        }
        for desired_id in desired.difference(&self.active_composer_terminal_surface_ids) {
            if let Some(surface) = self.composer_terminal_surfaces.get(desired_id) {
                surface.update(cx, |surface, cx| surface.set_active(true, cx));
            }
        }
        self.active_composer_terminal_surface_ids = desired;
    }

    pub(in crate::app) fn set_code_preview_visible(
        &mut self,
        visible: bool,
        cx: &mut Context<Self>,
    ) {
        // A detached panel is still the open panel: the workbench column stops
        // drawing it, but its terminals and editors keep running in the window
        // that does.
        let visible = visible || self.preview_window.is_some();
        if self.code_preview_visible == visible {
            return;
        }
        self.code_preview_visible = visible;
        self.code_workbench.update(cx, |workbench, cx| {
            workbench.set_preview_visible(visible, cx)
        });
    }

    /// Moves the editor panel between the workbench column and its
    /// own window. The panel entity changes host instead of being rebuilt, so
    /// open tabs, editor buffers, and terminals travel with it and there is
    /// never more than one panel.
    pub(crate) fn set_preview_window_detached(
        &mut self,
        origin_window: AnyWindowHandle,
        detached: bool,
        cx: &mut Context<Self>,
    ) {
        // The button and the setting are two views of one choice: whichever the
        // user reaches for, the next preview opens the same way.
        self.set_preview_window_mode(
            if detached {
                PreviewWindowMode::Window
            } else {
                PreviewWindowMode::Inline
            },
            cx,
        );
        if detached {
            self.detach_preview_window(origin_window, cx);
        } else {
            self.dock_preview_window(cx);
        }
    }

    /// Records where the editor panel opens, and moves a panel that is already
    /// open so the change is visible immediately instead of on the next open.
    pub(crate) fn set_preview_window_mode(
        &mut self,
        mode: PreviewWindowMode,
        cx: &mut Context<Self>,
    ) {
        if self.ui_state.workbench.preview_window_mode != mode {
            self.ui_state.workbench.preview_window_mode = mode;
            self.queue_ui_state();
        }
        if mode.is_window() {
            // Only a panel that is actually open travels; choosing the window
            // mode with the preview closed leaves it closed until it is opened.
            if self.code_preview_visible
                && let Some(window_handle) = self.window_handle
            {
                self.detach_preview_window(window_handle, cx);
            }
        } else {
            self.dock_preview_window(cx);
        }
        cx.notify();
    }

    /// Updates how editor tabs are arranged (single scrollable row or stacked
    /// multi-row) and applies the choice immediately to the open editor.
    pub(crate) fn set_editor_tab_display_mode(
        &mut self,
        mode: EditorTabDisplayMode,
        cx: &mut Context<Self>,
    ) {
        if self.ui_state.workbench.editor_tab_display_mode != mode {
            self.ui_state.workbench.editor_tab_display_mode = mode;
            self.queue_ui_state();
        }
        self.code_workbench.update(cx, |workbench, cx| {
            workbench.set_editor_tab_display_mode(mode, cx);
        });
        cx.notify();
    }

    pub(in crate::app) fn detach_preview_window(
        &mut self,
        origin_window: AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        if let Some(existing) = self.preview_window {
            // One panel, one window: a second pop-out request raises the window
            // that already hosts it rather than opening another.
            defer_window_activation(existing, cx, true, |_, _| {});
            return;
        }
        if self.preview_window_open_task.is_some() {
            return;
        }
        // The panel is what travels, so make sure it is open before the move.
        self.show_code_preview_inline(cx);
        self.code_workbench
            .update(cx, |workbench, cx| workbench.exit_fullscreen(cx));
        let window_bounds = WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(PREVIEW_WINDOW_WIDTH), px(PREVIEW_WINDOW_HEIGHT)),
            cx,
        ));
        let options = WindowOptions {
            window_bounds: Some(window_bounds),
            titlebar: Some(TitlebarOptions {
                title: Some(locale::text("Editor", "编辑器", "編輯器").into()),
                ..Default::default()
            }),
            app_id: release_application_id().ok().map(str::to_string),
            icon: window_icon().ok(),
            window_min_size: Some(size(
                px(PREVIEW_WINDOW_MIN_WIDTH),
                px(PREVIEW_WINDOW_MIN_HEIGHT),
            )),
            ..Default::default()
        };
        let code_workbench = self.code_workbench.clone();
        let appearance = self.ui_state.appearance.clone();
        // The theme is one process-wide palette, so this window has to apply the
        // same backdrop the workbench last did: a window that decided
        // differently would repaint every other window with its own choice.
        let backdrop = self.backdrop();
        let open_window = cx.open_window(options, move |window, cx| {
            theme::apply_appearance(&appearance, backdrop, Some(window), cx);
            let host = cx.new(|cx| PreviewWindowHost::new(code_workbench, window, cx));
            cx.new(|cx| Root::new(host, window, cx))
        });
        self.preview_window_open_task = Some(cx.spawn(async move |this, cx| {
            let opened = open_window.await;
            let _ = this.update(cx, |this, cx| {
                this.preview_window_open_task = None;
                let handle = match opened {
                    Ok(handle) => handle,
                    Err(error) => {
                        // Nothing moved, so the panel stays exactly where it was.
                        this.code_workbench.update(cx, |workbench, cx| {
                            workbench.set_preview_detached(false, cx)
                        });
                        let message = format!("failed to open the preview window: {error}");
                        eprintln!("{message}");
                        let _ = origin_window.update(cx, |_, window, cx| {
                            hint_layer::push(
                                window,
                                hint_notification(NotificationType::Error, message.clone()),
                                cx,
                            );
                        });
                        cx.notify();
                        return;
                    }
                };
                let handle: AnyWindowHandle = handle.into();
                this.preview_window = Some(handle);
                this.code_workbench
                    .update(cx, |workbench, cx| workbench.set_preview_detached(true, cx));
                cx.notify();
            });
        }));
    }

    /// Closes the detached window and hands the panel back to the workbench
    /// column. Every path that takes the panel down uses this, so the panel
    /// never ends up with no host.
    pub(in crate::app) fn dock_preview_window(&mut self, cx: &mut Context<Self>) {
        self.preview_window_open_task = None;
        let Some(handle) = self.take_preview_window(cx) else {
            return;
        };
        self.remove_preview_window(handle, cx);
        // Docking back is a move, not a close: the panel has to be visible in
        // the workbench again.
        self.show_code_preview_inline(cx);
        self.activate_workbench_window(cx);
    }

    /// Drops the detached window without reopening the panel inline, for the
    /// paths where the panel itself is being closed.
    pub(in crate::app) fn close_preview_window(&mut self, cx: &mut Context<Self>) {
        self.preview_window_open_task = None;
        let Some(handle) = self.take_preview_window(cx) else {
            return;
        };
        self.remove_preview_window(handle, cx);
    }

    /// Removes a window the workbench owns after the current update finishes.
    ///
    /// Both `on_window_closed` and `observe_window_activation` can fire
    /// synchronously during `remove_window`: deferring the OS removal lets
    /// `VibexWorkbench`'s lease end first, while the closing marker tells the
    /// close observer the hand-back is already accounted for.
    pub(in crate::app) fn remove_preview_window(
        &mut self,
        handle: AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        let closing = self.preview_window_closing.clone();
        cx.defer(move |cx| {
            closing.set(Some(handle.window_id()));
            let _ = handle.update(cx, |_, window, _| window.remove_window());
            closing.set(None);
        });
    }

    pub(in crate::app) fn take_preview_window(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<AnyWindowHandle> {
        let handle = self.preview_window.take()?;
        self.code_workbench.update(cx, |workbench, cx| {
            workbench.set_preview_detached(false, cx)
        });
        Some(handle)
    }

    /// A window this workbench owns was closed without it asking.
    ///
    /// The detached preview window hands the panel back inline, so it cannot
    /// disappear with the window. The workbench window going away takes the
    /// detached window with it instead, because the shell that owns the panel
    /// is the only surface that can host it inline.
    pub(in crate::app) fn handle_window_closed(
        &mut self,
        window_id: WindowId,
        cx: &mut Context<Self>,
    ) {
        if self.handle_session_popout_window_closed(window_id, cx) {
            return;
        }
        if self.preview_window.map(|handle| handle.window_id()) == Some(window_id) {
            self.preview_window = None;
            self.code_workbench.update(cx, |workbench, cx| {
                workbench.set_preview_detached(false, cx)
            });
            // Closing the window is a request to work inline, not a one-off
            // move: leaving the setting on the window mode would pop the panel
            // straight back out the next time it opens.
            if self.ui_state.workbench.preview_window_mode.is_window() {
                self.ui_state.workbench.preview_window_mode = PreviewWindowMode::Inline;
                self.queue_ui_state();
            }
            self.show_code_preview_inline(cx);
            self.activate_workbench_window(cx);
            cx.notify();
            return;
        }
        if self.window_handle.map(|handle| handle.window_id()) == Some(window_id) {
            self.window_handle = None;
            // The tabs survive: the panel is only rehosted, and the next
            // workbench window renders it inline again.
            self.close_preview_window(cx);
        }
    }

    pub(in crate::app) fn activate_workbench_window(&mut self, cx: &mut Context<Self>) {
        let Some(handle) = self.window_handle else {
            return;
        };
        if !cx.windows().contains(&handle) {
            self.window_handle = None;
            return;
        }
        let workbench = cx.weak_entity();
        cx.defer(move |cx| {
            if handle
                .update(cx, |_, window, cx| {
                    window.activate_window();
                    cx.activate(true);
                })
                .is_err()
                && let Some(workbench) = workbench.upgrade()
            {
                workbench.update(cx, |workbench, _| {
                    if workbench
                        .window_handle
                        .is_some_and(|current| current.window_id() == handle.window_id())
                    {
                        workbench.window_handle = None;
                    }
                });
            }
        });
    }

    pub(in crate::app) fn set_code_workspace_surface_visibility(
        &mut self,
        files_visible: bool,
        git_visible: bool,
        cx: &mut Context<Self>,
    ) {
        if self.code_files_surface_visible == files_visible
            && self.code_git_surface_visible == git_visible
        {
            return;
        }
        self.code_files_surface_visible = files_visible;
        self.code_git_surface_visible = git_visible;
        self.code_workbench.update(cx, |workbench, cx| {
            workbench.set_workspace_surface_visibility(files_visible, git_visible, cx)
        });
    }

    pub(in crate::app) fn set_code_side_chat_supported(
        &mut self,
        supported: bool,
        cx: &mut Context<Self>,
    ) {
        if self.code_side_chat_supported == supported {
            return;
        }
        self.code_side_chat_supported = supported;
        self.code_workbench.update(cx, |workbench, cx| {
            workbench.set_side_chat_supported(supported, cx)
        });
    }

    pub(in crate::app) fn select_composer_terminal(
        &mut self,
        terminal_id: TerminalId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self
            .composer_terminals
            .iter()
            .any(|terminal| terminal.id == terminal_id)
        {
            return;
        }
        let terminal = self
            .composer_terminals
            .iter()
            .find(|terminal| terminal.id == terminal_id)
            .cloned();
        self.selected_composer_terminal_id = Some(terminal_id.clone());
        self.composer_terminal_split
            .focus_terminal(terminal_id.as_str());
        self.show_composer_terminal(cx);
        self.clear_suggestions();
        if let Some(terminal) = terminal
            && let Some(surface) = self.ensure_composer_terminal_surface(terminal, window, cx)
        {
            self.sync_composer_terminal_surface_activity(cx);
            surface.update(cx, |surface, cx| surface.focus_input(window, cx));
        }
        cx.notify();
    }

    /// Whether the Composer's terminal button should raise the bottom panel
    /// instead of turning the input into a terminal.
    pub(in crate::app) fn composer_terminal_opens_in_panel(&self) -> bool {
        !self
            .ui_state
            .terminal_preferences
            .open_mode
            .replaces_composer()
    }

    /// Whether a Composer terminal is on screen right now, in whichever host
    /// the preference names.
    pub(in crate::app) fn composer_terminal_surface_visible(&self) -> bool {
        if self.composer_terminal_opens_in_panel() {
            self.composer_terminal_panel_open
        } else {
            self.composer_terminal_mode
        }
    }

    /// Puts the selected terminal on screen in the host the preference names.
    /// Both hosts are mutually exclusive: a terminal is either the Composer or
    /// a panel under it, and leaving the other host armed would render two
    /// live surfaces for one PTY.
    pub(in crate::app) fn show_composer_terminal(&mut self, cx: &mut Context<Self>) {
        if self.composer_terminal_opens_in_panel() {
            self.composer_terminal_mode = false;
            self.set_composer_terminal_panel_open(true, cx);
        } else {
            self.composer_terminal_panel_open = false;
            self.composer_terminal_panel_mounted = false;
            self.composer_terminal_mode = true;
        }
    }

    /// Raises or lowers the Composer's bottom terminal panel.
    ///
    /// Lowering keeps the panel mounted for one transition so the Composer
    /// settles back down instead of snapping; a hidden panel with no terminals
    /// left has nothing to animate and unmounts at once.
    pub(in crate::app) fn set_composer_terminal_panel_open(
        &mut self,
        open: bool,
        cx: &mut Context<Self>,
    ) {
        if self.composer_terminal_panel_open == open {
            if open && !self.composer_terminal_panel_mounted {
                self.composer_terminal_panel_mounted = true;
                cx.notify();
            }
            return;
        }
        self.composer_terminal_panel_open = open;
        self.composer_terminal_panel_close_task = None;
        if open {
            self.composer_terminal_panel_mounted = true;
        } else if self.ui_state.appearance.reduced_motion || self.composer_terminals.is_empty() {
            self.composer_terminal_panel_mounted = false;
        } else if self.composer_terminal_panel_mounted {
            self.composer_terminal_panel_close_task = Some(cx.spawn(async move |entity, cx| {
                cx.background_executor()
                    .timer(COMPOSER_TERMINAL_PANEL_TRANSITION_DURATION)
                    .await;
                let _ = entity.update(cx, |this, cx| {
                    this.composer_terminal_panel_close_task = None;
                    if !this.composer_terminal_panel_open {
                        this.composer_terminal_panel_mounted = false;
                        cx.notify();
                    }
                });
            }));
        }
        self.sync_composer_terminal_surface_activity(cx);
        cx.notify();
    }

    pub(in crate::app) fn switch_to_composer_terminal(
        &mut self,
        window_handle: AnyWindowHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let terminal_id = self
            .selected_composer_terminal_id
            .clone()
            .filter(|selected| {
                self.composer_terminals
                    .iter()
                    .any(|terminal| &terminal.id == selected)
            })
            .or_else(|| {
                self.composer_terminals
                    .first()
                    .map(|terminal| terminal.id.clone())
            });
        if let Some(terminal_id) = terminal_id {
            self.select_composer_terminal(terminal_id, window, cx);
        } else {
            self.show_composer_terminal(cx);
            self.clear_suggestions();
            self.create_composer_terminal(window_handle, cx);
        }
    }

    /// The Composer terminal button. In panel mode it toggles the panel; in
    /// Composer mode it swaps the input for the terminal.
    pub(in crate::app) fn toggle_composer_terminal(
        &mut self,
        window_handle: AnyWindowHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.composer_terminal_opens_in_panel() && self.composer_terminal_panel_open {
            self.set_composer_terminal_panel_open(false, cx);
            if let Some(input) = self.composer_input_entity() {
                input.update(cx, |input, cx| input.focus(window, cx));
            }
            return;
        }
        self.switch_to_composer_terminal(window_handle, window, cx);
    }

    /// Opens a workspace file in the editor panel, wherever the panel is.
    ///
    /// The tab comes first and the reveal second, the same order
    /// [`Self::open_web_link`] uses. The reveal is what opens the panel or
    /// raises the window that already hosts it, so running it first raises a
    /// host whose contents are still the file the reader was looking at: the
    /// panel comes forward showing the old tab and the click reads as spent.
    /// Opening first means the panel is brought forward with the tab the click
    /// named already on top, whether it is docked, floating, or popped out.
    pub(in crate::app) fn open_code_file(
        &mut self,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_code_file_at_line(path, None, window, cx);
    }

    pub(in crate::app) fn open_code_file_at_line(
        &mut self,
        path: String,
        line: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let revealed_directory = self.code_workbench.update(cx, |workbench, cx| {
            workbench.try_reveal_directory(&path, cx)
        });
        if revealed_directory {
            self.reveal_file_in_right_rail(cx);
            return;
        }
        self.code_workbench.update(cx, |workbench, cx| {
            workbench.open_file_at_line(path, line, window, cx)
        });
        self.reveal_code_preview(cx);
    }

    pub(in crate::app) fn composer_attachment_workspace_root(&self) -> Option<String> {
        if self.new_session_open {
            return self
                .new_session_workspace
                .selected_workspace()
                .map(|workspace| workspace.root_path.clone())
                .or_else(|| {
                    let workspace_id = self.new_session_workspace.origin_workspace_id.as_ref()?;
                    self.workspaces
                        .iter()
                        .find(|(_, workspace)| &workspace.id == workspace_id)
                        .map(|(_, workspace)| workspace.root_path.clone())
                })
                .or_else(|| {
                    (!self.new_session_workspace.project_root.trim().is_empty())
                        .then(|| self.new_session_workspace.project_root.clone())
                });
        }
        self.selected_session()
            .map(|session| session.workspace_root.clone())
    }

    pub(in crate::app) fn composer_attachment_tab_path(
        &self,
        attachment: &ComposerAttachment,
    ) -> Option<String> {
        let workspace_root = self.composer_attachment_workspace_root()?;
        agent_file_operation_preview_path(
            attachment.path.as_deref()?,
            Some(workspace_root.as_str()),
        )
    }

    pub(in crate::app) fn open_composer_attachment_in_tab(
        &mut self,
        attachment: &ComposerAttachment,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = attachment.path.clone() else {
            return;
        };
        self.open_workspace_reference_in_tab(&path, window, cx);
    }

    /// Opens a web address according to the configured Browser preference.
    ///
    /// In embedded-browser mode, a link opens in this window's panel and falls
    /// back to the local default application when the panel cannot host a page.
    /// In system-default mode, the link goes directly to the local default
    /// application.
    pub(in crate::app) fn open_web_link(
        &mut self,
        url: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.ui_state.browser.link_open_mode.uses_embedded_browser() {
            let opened = self.code_workbench.update(cx, |workbench, cx| {
                workbench.open_web_link(url.to_string(), window, cx)
            });
            if opened {
                self.reveal_code_preview(cx);
                return;
            }
        }
        if self.remote_client.is_some() && parse_remote_localhost_port(url).is_some() {
            self.open_remote_localhost_forwarded_url(url.to_string(), window, cx);
            return;
        }
        if let Err(error) = validate_external_open_url(url)
            .and_then(|validated| crate::platform::open_external_url(&validated.url))
        {
            self.agent_error = Some(format!("{}: {}", error.code, error.message));
            cx.notify();
        }
    }

    /// Open the workspace file a composer token refers to.
    ///
    /// A mention chip answers a click the way the same path in an attachment
    /// does: the workspace it belongs to comes forward and the file opens in a
    /// tab. Tokens that name no file — a `/command`, a `$skill` — have nothing
    /// to open and leave the click alone.
    pub(in crate::app) fn open_composer_token_reference(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(path) = composer_token_reference_path(id) {
            let path = path.to_string();
            self.open_workspace_reference_in_tab(&path, window, cx);
            return;
        }
        if let Some(mention) = VibexUseMention::parse(id)
            && mention.kind == vibex_core::VibexUseMentionKind::Session
            && let Some(session_id) = mention.reference.session_id()
        {
            let label_is_side_chat = mention.label.as_deref().is_some_and(|label| {
                vibex_ui::inline_token::split_side_chat_mention_label(label).is_some()
            });
            let unknown_outside_sidebar = self.sessions.iter().all(|s| s.id != session_id)
                && !self.delegated_sessions.contains_key(session_id.as_str());
            if self.is_side_chat_session_id(session_id.as_str())
                || (label_is_side_chat && unknown_outside_sidebar)
            {
                self.open_existing_side_chat_from_reference(session_id, cx);
            } else {
                self.select_session(session_id, cx);
            }
            return;
        }
        let known = self.known_inline_entities();
        if let Some(token) = vibex_ui::inline_token::classify_vibex_uri(id, None, &known) {
            self.activate_inline_token(token, window, cx);
        }
    }

    pub(in crate::app) fn open_workspace_reference_in_tab(
        &mut self,
        path: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(workspace_root) = self.composer_attachment_workspace_root() else {
            return;
        };
        let Some(path) = agent_file_operation_preview_path(path, Some(workspace_root.as_str()))
        else {
            return;
        };
        if self.new_session_open {
            self.sync_code_workbench_for_new_session(cx);
        } else if let Some(workspace) = self
            .workspaces
            .iter()
            .find(|(_, workspace)| {
                std::path::Path::new(&workspace.root_path) == std::path::Path::new(&workspace_root)
            })
            .map(|(_, workspace)| workspace.clone())
        {
            self.activate_workspace(workspace, cx);
        }
        self.open_code_file(path, window, cx);
    }

    /// Retain the text-view state of one Markdown surface and return it.
    ///
    /// Rendering belongs to gpui-component; this keeps the parse, the
    /// selection and the find-bar highlights across frames, and hands the
    /// state the source only when that source actually changed.
    pub(in crate::app) fn markdown_text_state(
        &mut self,
        id: &str,
        source: &Arc<str>,
        search: Option<&SessionSearchHighlight>,
        streaming: bool,
        cx: &mut Context<Self>,
    ) -> Entity<TextViewState> {
        // Recorded as painted by the view that is rendering right now, so a
        // retained unit view can observe the surfaces its own rows own without
        // guessing their ids.
        self.timeline_painted_markdown_surfaces
            .insert(id.to_string());
        #[cfg(test)]
        {
            self.markdown_surfaces_built += 1;
        }
        let query = search.map(|highlight| highlight.query.clone());
        let active = search.is_some_and(|highlight| highlight.active);
        let owner = self.markdown_surface_owner();
        let last_painted = self.next_markdown_surface_stamp();
        if let Some(entry) = markdown_surface_entry(self, &owner, id) {
            entry.last_painted = last_painted;
            let state = entry.state.clone();
            let query_changed = entry.query != query || entry.active != active;
            if query_changed {
                entry.query = query;
                entry.active = active;
                entry.searched = None;
            }
            let unchanged = entry.source.len() == source.len()
                && (Arc::ptr_eq(&entry.source, source) || entry.source.as_ref() == source.as_ref());
            if !unchanged || entry.streaming != streaming {
                let (prepared_source, prepared_edits) = if unchanged {
                    (entry.prepared_source.clone(), None)
                } else {
                    let (prepared, edits) = crate::markdown::prepare_markdown_source(source);
                    (prepared, Some(edits))
                };
                let source_changed =
                    !unchanged && prepared_source.as_ref() != entry.prepared_source.as_ref();
                let appended =
                    source_changed && prepared_source.starts_with(entry.prepared_source.as_ref());
                let before_committed = state.read(cx).rendered_text();
                state.update(cx, |state, cx| {
                    crate::markdown::update_timeline_text(
                        state,
                        &entry.prepared_source,
                        &prepared_source,
                        streaming,
                        cx,
                    )
                });
                let (after_committed, is_parsing) = {
                    let read = state.read(cx);
                    (read.rendered_text(), read.is_parsing())
                };
                if is_parsing || (appended && after_committed == before_committed) {
                    entry.parse_pending = true;
                } else if source_changed {
                    entry.parse_pending = false;
                    if entry.last_committed != after_committed {
                        entry.last_committed = after_committed;
                        entry.parse_generation = entry.parse_generation.wrapping_add(1);
                    }
                }
                entry.source = source.clone();
                entry.prepared_source = prepared_source;
                if let Some(edits) = prepared_edits {
                    entry.prepared_edits = edits;
                }
                entry.streaming = streaming;
            }
            if query_changed || !unchanged {
                // The parse may already have landed (small documents parse on
                // the spot), so try in the same frame; the observer covers the
                // documents that land later.
                self.refresh_markdown_search_highlights(&owner, id, cx);
            }
            return state;
        }

        let (prepared_source, prepared_edits) = crate::markdown::prepare_markdown_source(source);
        let state = cx.new(|cx| {
            TextViewState::markdown(&prepared_source, cx)
                .hit_testable(true)
                .motion(crate::markdown::timeline_text_motion(streaming))
        });
        let (last_committed, parse_pending) = {
            let read = state.read(cx);
            (read.rendered_text(), read.is_parsing())
        };
        let key = id.to_string();
        let observed_owner = owner.clone();
        let observed = cx.observe(&state, move |this, state, cx| {
            this.handle_markdown_surface_state_changed(&observed_owner, &key, &state, cx);
        });
        let table = self.markdown_surface_table(&owner);
        if table.len() >= MARKDOWN_TEXT_STATE_LIMIT
            && let Some(evicted) = table
                .iter()
                .min_by_key(|(_, entry)| entry.last_painted)
                .map(|(candidate, _)| candidate.clone())
        {
            // The least recently painted surface goes, because it is the one
            // this session has stopped drawing. A bound is still arbitrary: an
            // evicted surface simply reparses when it is painted again. Key
            // order was neither of those things — it dropped whichever surface
            // sorted first, which is a row the current frame is painting, and
            // re-creating its text view every frame is what made the timeline
            // blink while the child Agent rail was open.
            table.remove(&evicted);
        }
        table.insert(
            id.to_string(),
            MarkdownTextState {
                state: state.clone(),
                _observed: observed,
                source: source.clone(),
                prepared_source,
                prepared_edits,
                streaming,
                query,
                active,
                searched: None,
                owner_turn_id: None,
                last_committed,
                parse_pending,
                parse_generation: 0,
                last_painted,
            },
        );
        state
    }

    pub(in crate::app) fn handle_markdown_surface_state_changed(
        &mut self,
        owner: &MarkdownSurfaceOwner,
        id: &str,
        state: &Entity<TextViewState>,
        cx: &mut Context<Self>,
    ) {
        self.refresh_markdown_search_highlights(owner, id, cx);
        let (next_committed, is_parsing) = {
            let read = state.read(cx);
            (read.rendered_text(), read.is_parsing())
        };
        let invalidated_turn_id = if let Some(entry) = markdown_surface_entry(self, owner, id) {
            let committed_changed = entry.last_committed != next_committed;
            let pending_cleared = entry.parse_pending && !is_parsing;
            if committed_changed || pending_cleared {
                entry.last_committed = next_committed;
                entry.parse_pending = is_parsing;
                if committed_changed {
                    entry.parse_generation = entry.parse_generation.wrapping_add(1);
                }
                entry.owner_turn_id.clone()
            } else {
                None
            }
        } else {
            None
        };
        if *owner == MarkdownSurfaceOwner::BorrowedView
            && let Some(turn_id) = invalidated_turn_id
        {
            let removed_cached = self.timeline_turn_views.remove(&turn_id).is_some();
            let removed_settled = self
                .timeline_settled_turn_measured_fingerprints
                .remove(&turn_id)
                .is_some();
            if removed_cached || removed_settled {
                self.notify_timeline_surface_views_only(cx);
            }
        }
    }

    /// The session whose timeline owns the Markdown surfaces being painted now.
    pub(in crate::app) fn markdown_surface_owner(&self) -> MarkdownSurfaceOwner {
        match self.child_agent_render_session.as_ref() {
            Some(session_id) => MarkdownSurfaceOwner::ChildAgent(session_id.as_str().to_string()),
            None => MarkdownSurfaceOwner::BorrowedView,
        }
    }

    /// The table a session's Markdown surfaces are retained in, created on use.
    pub(in crate::app) fn markdown_surface_table(
        &mut self,
        owner: &MarkdownSurfaceOwner,
    ) -> &mut BTreeMap<String, MarkdownTextState> {
        match owner {
            MarkdownSurfaceOwner::BorrowedView => &mut self.markdown_text_states,
            MarkdownSurfaceOwner::ChildAgent(session_id) => self
                .child_agent_markdown_states
                .entry(session_id.clone())
                .or_default(),
        }
    }

    /// A paint stamp for [`MarkdownTextState::last_painted`].
    pub(in crate::app) fn next_markdown_surface_stamp(&mut self) -> u64 {
        self.markdown_surface_clock = self.markdown_surface_clock.wrapping_add(1);
        self.markdown_surface_clock
    }

    /// Search one surface's rendered document for the find-bar query and paint
    /// the hits.
    ///
    /// Runs from the parse observer as well as from a query change, so the
    /// highlights land on the rendered text rather than on the source.
    pub(in crate::app) fn refresh_markdown_search_highlights(
        &mut self,
        owner: &MarkdownSurfaceOwner,
        id: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = markdown_surface_entry(self, owner, id) else {
            return;
        };
        let Some(query) = entry.query.clone() else {
            // Closing the find bar drops the query, and the highlights have to
            // go with it. `searched` was already cleared when the query
            // changed, so it cannot say whether the surface still paints hits:
            // clearing is idempotent, and the state only notifies when it had
            // any.
            entry.searched = None;
            entry
                .state
                .update(cx, |state, cx| state.clear_range_highlights(cx));
            return;
        };
        let state = entry.state.clone();
        let text = state.read(cx).rendered_text();
        if entry.searched.as_ref() == Some(&text) {
            return;
        }
        entry.searched = Some(text.clone());
        let style = session_search_keyword_highlight(entry.active, cx);
        let background = style.background_color.unwrap_or_default();
        let highlights = session_search_match_ranges(text.as_str(), &query)
            .into_iter()
            .map(|range| {
                let highlight = RangeHighlight::new(range, background);
                match style.color {
                    Some(foreground) => highlight.with_foreground(foreground),
                    None => highlight,
                }
            });
        state.update(cx, |state, cx| {
            let _ = state.set_range_highlights(highlights, cx);
        });
    }

    /// Open the destination a rendered Markdown link points at.
    ///
    /// The text view reports the destination exactly as the document wrote it:
    /// an external URL opens in the system browser, a fragment stays in place,
    /// and anything else is a workspace path relative to the document.
    pub(in crate::app) fn open_markdown_link(
        &mut self,
        url: &str,
        base_path: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(token) = vibex_ui::inline_token::decode_inline_token_url(url, "") {
            self.activate_inline_token(token, window, cx);
            return;
        }
        if url.trim().to_ascii_lowercase().starts_with("vibex://") {
            let known = self.known_inline_entities();
            if let Some(token) = vibex_ui::inline_token::classify_vibex_uri(url, None, &known) {
                self.activate_inline_token(token, window, cx);
                return;
            }
        }
        match markdown_link_kind(url) {
            MarkdownLinkKind::Web => {
                self.open_web_link(url, window, cx);
                return;
            }
            MarkdownLinkKind::Unsupported => return,
            MarkdownLinkKind::Local => {}
        }
        let workspace_root = self
            .selected_session()
            .map(|session| session.workspace_root.as_str());
        // A `file:` URL or a Windows drive path is a platform path, not a
        // workspace link: the first parses as its own scheme and the second as
        // a one-letter scheme, and `resolve_workspace_path` rejects the drive's
        // `:`. Both are handed to the resolver that compares real paths, with
        // any editor location and POSIX drive slash removed first.
        if is_file_url(url) || is_windows_drive_path(url) {
            let destination = local_file_path(url);
            if let Some(target) = agent_file_operation_preview_path(&destination, workspace_root) {
                self.open_code_file(target, window, cx);
            } else if let Some(local) = agent_file_operation_platform_path(&destination)
                && local.is_absolute()
            {
                // A local file outside the session workspace still opens: the
                // preview accepts an absolute external path.
                self.open_code_file(local.to_string_lossy().into_owned(), window, cx);
            }
            return;
        }
        let Some(resolved) = resolve_workspace_path(base_path, url) else {
            return;
        };
        if let Some(target) = agent_markdown_preview_path(url, &resolved, workspace_root) {
            self.open_code_file(target, window, cx);
        }
    }

    pub(crate) fn create_composer_terminal(
        &mut self,
        window_handle: AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        if self.agent_action_pending {
            return;
        }
        let (Some(transport), Some(session)) = (
            self.terminal_transport(cx),
            self.selected_session().cloned(),
        ) else {
            self.agent_error = Some("Select a session before creating a terminal".into());
            cx.notify();
            return;
        };
        self.agent_action_pending = true;
        self.agent_error = None;
        let generation = self.session_generation;
        let terminal_number = self.composer_terminals.len().saturating_add(1);
        let project_root = (session.workspace_mode == WorkspaceMode::CurrentCheckout)
            .then(|| {
                self.workspaces
                    .iter()
                    .find(|(project, _)| project.id == session.project_id)
                    .map(|(project, _)| project.root_path.as_str())
            })
            .flatten();
        let selected_file_path = self.ui_state.workbench.selected_file_path.clone();
        let (terminal_root, cwd) = terminal_preference_target(
            &session.workspace_root,
            project_root,
            selected_file_path.as_deref(),
            &self.ui_state.terminal_preferences.working_directory,
        );
        let request = TerminalCreateRequest {
            workspace_id: session.workspace_id,
            title: Some(format!(
                "{} {terminal_number}",
                locale::text("Terminals", "终端", "終端")
            )),
            shell: if self.remote_client.is_some() {
                None
            } else {
                this_terminal_shell(&self.ui_state.terminal_preferences.shell)
            },
            cwd,
            rows: 18,
            cols: 100,
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            transport
                .transport
                .create_terminal(std::path::Path::new(&terminal_root), request)
                .await
                .map_err(|error| {
                    vibex_core::VibexError::new(
                        vibex_core::ErrorCategory::Storage,
                        error.code,
                        error.message,
                    )
                })
        });
        let entity = cx.weak_entity();
        self.agent_action_task = Some(cx.spawn(async move |_, cx| {
            let outcome = runner.await;
            let _ = cx.update_window(window_handle, |_, window, cx| {
                let _ = entity.update(cx, |this, cx| {
                    this.agent_action_pending = false;
                    if this.session_generation != generation {
                        return;
                    }
                    match outcome {
                        Ok(Ok(terminal)) => {
                            let terminal_id = terminal.id.clone();
                            this.selected_composer_terminal_id = Some(terminal_id.clone());
                            this.show_composer_terminal(cx);
                            this.composer_terminals
                                .retain(|item| item.id != terminal_id);
                            this.composer_terminals.push(terminal.clone());
                            let terminal_id = terminal_id.as_str().to_string();
                            let target_pane = this.pending_composer_terminal_pane_id.take();
                            this.composer_terminal_split
                                .add_terminal_to_pane(&terminal_id, target_pane.as_deref());
                            let mut terminal_state_changed = false;
                            if !this.ui_state.composer.terminal_ids.contains(&terminal_id) {
                                this.ui_state
                                    .composer
                                    .terminal_ids
                                    .push(terminal_id.clone());
                                terminal_state_changed = true;
                            }
                            if !this.ui_state.terminal.tab_order.contains(&terminal_id) {
                                this.ui_state.terminal.tab_order.push(terminal_id);
                                terminal_state_changed = true;
                            }
                            if terminal_state_changed {
                                this.queue_ui_state();
                            }
                            if let Some(surface) =
                                this.ensure_composer_terminal_surface(terminal, window, cx)
                            {
                                // A terminal the reader just asked for takes
                                // the keyboard. In panel mode the Composer is
                                // still on screen above it and would otherwise
                                // keep typing where the reader cannot see it.
                                surface.update(cx, |surface, cx| surface.focus_input(window, cx));
                            }
                            this.sync_composer_terminal_surface_activity(cx);
                        }
                        Ok(Err(error)) => {
                            this.agent_error = Some(format!(
                                "terminal create failed: {}: {}",
                                error.code, error.message
                            ));
                        }
                        Err(error) => {
                            this.agent_error =
                                Some(format!("terminal create task failed: {error}"));
                        }
                    }
                    cx.notify();
                });
            });
        }));
    }

    pub(in crate::app) fn preview_terminal_target(
        &self,
    ) -> Option<(vibex_core::WorkspaceId, String, WorkspaceMode, ProjectId)> {
        if self.new_session_open {
            return self.new_session_target_workspace().map(|workspace| {
                (
                    workspace.id,
                    workspace.root_path,
                    workspace.mode,
                    workspace.project_id,
                )
            });
        }
        self.selected_session().map(|session| {
            (
                session.workspace_id.clone(),
                session.workspace_root.clone(),
                session.workspace_mode,
                session.project_id.clone(),
            )
        })
    }

    pub(crate) fn create_preview_terminal(
        &mut self,
        window_handle: AnyWindowHandle,
        pane_id: Option<String>,
        cwd_source: Option<(String, FileEntryKind)>,
        cx: &mut Context<Self>,
    ) {
        if self.agent_action_pending {
            return;
        }
        let target = self.preview_terminal_target();
        let (Some(transport), Some((workspace_id, workspace_root, workspace_mode, project_id))) =
            (self.terminal_transport(cx), target)
        else {
            if self.new_session_open {
                self.new_session_error =
                    Some("Select a workspace before creating a terminal".into());
            } else {
                self.agent_error = Some("Select a session before creating a terminal".into());
            }
            cx.notify();
            return;
        };
        if self.new_session_open {
            self.sync_code_workbench_for_new_session(cx);
        }
        self.agent_action_pending = true;
        if self.new_session_open {
            self.new_session_error = None;
        } else {
            self.agent_error = None;
        }
        let generation = self.session_generation;
        let target_workspace_id = workspace_id.clone();
        let project_root = (workspace_mode == WorkspaceMode::CurrentCheckout)
            .then(|| {
                self.workspaces
                    .iter()
                    .find(|(project, _)| project.id == project_id)
                    .map(|(project, _)| project.root_path.as_str())
            })
            .flatten();
        let selected_file_path = self
            .code_workbench
            .read(cx)
            .selected_file_path()
            .map(str::to_owned)
            .or_else(|| {
                (!self.new_session_open)
                    .then(|| self.ui_state.workbench.selected_file_path.clone())
                    .flatten()
            });
        let explicit_cwd = cwd_source
            .as_ref()
            .and_then(|(path, kind)| terminal_cwd_for_workspace_target(path, *kind));
        let (terminal_root, preferred_cwd) = terminal_preference_target(
            &workspace_root,
            project_root,
            selected_file_path.as_deref(),
            &self.ui_state.terminal_preferences.working_directory,
        );
        let cwd = explicit_cwd.or(preferred_cwd);
        let request = TerminalCreateRequest {
            workspace_id,
            title: Some(PREVIEW_TERMINAL_TITLE.into()),
            shell: if self.remote_client.is_some() {
                None
            } else {
                this_terminal_shell(&self.ui_state.terminal_preferences.shell)
            },
            cwd,
            rows: 28,
            cols: 100,
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            transport
                .transport
                .create_terminal(std::path::Path::new(&terminal_root), request)
                .await
                .map_err(|error| {
                    vibex_core::VibexError::new(
                        vibex_core::ErrorCategory::Storage,
                        error.code,
                        error.message,
                    )
                })
        });
        let entity = cx.weak_entity();
        self.agent_action_task = Some(cx.spawn(async move |_, cx| {
            let outcome = runner.await;
            let _ = cx.update_window(window_handle, |_, window, cx| {
                let _ = entity.update(cx, |this, cx| {
                    this.agent_action_pending = false;
                    if this.session_generation != generation {
                        return;
                    }
                    match outcome {
                        Ok(Ok(terminal)) => {
                            let terminal_id = terminal.id.clone();
                            let opened = this.code_workbench.update(cx, |workbench, cx| {
                                if !workbench.workspace_is_active(&target_workspace_id) {
                                    return false;
                                }
                                workbench.register_terminal(terminal, cx);
                                workbench.open_terminal_in_pane(
                                    terminal_id,
                                    pane_id.clone(),
                                    window,
                                    cx,
                                );
                                true
                            });
                            if opened {
                                this.reveal_code_preview(cx);
                            }
                        }
                        Ok(Err(error)) => {
                            let message = format!(
                                "terminal create failed: {}: {}",
                                error.code, error.message
                            );
                            if this.new_session_open {
                                this.new_session_error = Some(message);
                            } else {
                                this.agent_error = Some(message);
                            }
                        }
                        Err(error) => {
                            let message = format!("terminal create task failed: {error}");
                            if this.new_session_open {
                                this.new_session_error = Some(message);
                            } else {
                                this.agent_error = Some(message);
                            }
                        }
                    }
                    cx.notify();
                });
            });
        }));
    }

    pub(in crate::app) fn kill_composer_terminal(
        &mut self,
        terminal_id: TerminalId,
        cx: &mut Context<Self>,
    ) {
        self.kill_composer_terminals(vec![terminal_id], cx);
    }

    pub(in crate::app) fn kill_composer_terminals(
        &mut self,
        terminal_ids: Vec<TerminalId>,
        cx: &mut Context<Self>,
    ) {
        if self.agent_action_pending {
            return;
        }
        let Some(transport) = self.terminal_transport(cx) else {
            return;
        };
        let composer_ids = self
            .composer_terminals
            .iter()
            .map(|terminal| terminal.id.as_str().to_string())
            .collect::<BTreeSet<_>>();
        let mut seen = BTreeSet::new();
        let terminal_ids = terminal_ids
            .into_iter()
            .filter(|terminal_id| {
                composer_ids.contains(terminal_id.as_str())
                    && seen.insert(terminal_id.as_str().to_string())
            })
            .collect::<Vec<_>>();
        if terminal_ids.is_empty() {
            return;
        }
        self.agent_action_pending = true;
        self.agent_error = None;
        let generation = self.session_generation;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let mut closed = Vec::new();
            let mut errors = Vec::new();
            for terminal_id in terminal_ids {
                match transport.transport.close_terminal(&terminal_id).await {
                    Ok(_) => closed.push(terminal_id),
                    Err(error) if error.code == "terminal_not_found" => closed.push(terminal_id),
                    Err(error) => errors.push(format!("{}: {}", error.code, error.message)),
                }
            }
            (closed, errors)
        });
        let entity = cx.weak_entity();
        self.agent_action_task = Some(cx.spawn(async move |_, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                this.agent_action_pending = false;
                if this.session_generation != generation {
                    return;
                }
                match outcome {
                    Ok((closed, errors)) => {
                        let closed_ids = closed
                            .iter()
                            .map(|terminal_id| terminal_id.as_str().to_string())
                            .collect::<BTreeSet<_>>();
                        this.composer_terminals
                            .retain(|terminal| !closed_ids.contains(terminal.id.as_str()));
                        this.ui_state
                            .composer
                            .terminal_ids
                            .retain(|id| !closed_ids.contains(id));
                        this.ui_state
                            .terminal
                            .tab_order
                            .retain(|id| !closed_ids.contains(id));
                        this.ui_state
                            .terminal_tab_titles
                            .retain(|id, _| !closed_ids.contains(id));
                        for terminal_id in &closed_ids {
                            this.composer_terminal_surfaces.remove(terminal_id);
                        }
                        let ordered_ids = this
                            .composer_terminals
                            .iter()
                            .map(|terminal| terminal.id.as_str().to_string())
                            .collect::<Vec<_>>();
                        this.composer_terminal_split
                            .sync_terminals(&ordered_ids, None);
                        if this
                            .selected_composer_terminal_id
                            .as_ref()
                            .is_some_and(|selected| closed_ids.contains(selected.as_str()))
                        {
                            this.selected_composer_terminal_id = this
                                .composer_terminal_split
                                .focused_active_terminal_id()
                                .and_then(|active_id| {
                                    this.composer_terminals
                                        .iter()
                                        .find(|terminal| terminal.id.as_str() == active_id)
                                        .map(|terminal| terminal.id.clone())
                                })
                                .or_else(|| {
                                    this.composer_terminals
                                        .first()
                                        .map(|terminal| terminal.id.clone())
                                });
                        }
                        if this.selected_composer_terminal_id.is_none() {
                            this.composer_terminal_mode = false;
                            this.composer_terminal_expanded = false;
                            // The last terminal is gone, so the panel has
                            // nothing left to hold open and lowers at once.
                            this.set_composer_terminal_panel_open(false, cx);
                        }
                        this.sync_composer_terminal_surface_activity(cx);
                        if !errors.is_empty() {
                            this.agent_error =
                                Some(format!("terminal close failed: {}", errors.join("; ")));
                        }
                        this.queue_ui_state();
                    }
                    Err(error) => {
                        this.agent_error = Some(format!("terminal close task failed: {error}"));
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(in crate::app) fn switch_composer_terminal_shell(
        &mut self,
        terminal_id: TerminalId,
        shell: String,
        cx: &mut Context<Self>,
    ) {
        if self.agent_action_pending
            || self
                .composer_terminals
                .iter()
                .find(|terminal| terminal.id == terminal_id)
                .is_none_or(|terminal| terminal.shell == shell)
        {
            return;
        }
        let Some(transport) = self.terminal_transport(cx) else {
            return;
        };
        self.agent_action_pending = true;
        self.agent_error = None;
        let generation = self.session_generation;
        let request = TerminalSwitchShellRequest {
            terminal_id: terminal_id.clone(),
            shell,
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            transport
                .transport
                .switch_shell(request)
                .await
                .map_err(|error| {
                    vibex_core::VibexError::new(
                        vibex_core::ErrorCategory::Storage,
                        error.code,
                        error.message,
                    )
                })
        });
        let entity = cx.weak_entity();
        self.agent_action_task = Some(cx.spawn(async move |_, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                this.agent_action_pending = false;
                if this.session_generation != generation {
                    return;
                }
                match outcome {
                    Ok(Ok(session)) => {
                        if let Some(terminal) = this
                            .composer_terminals
                            .iter_mut()
                            .find(|terminal| terminal.id == terminal_id)
                        {
                            *terminal = session.clone();
                        }
                        if let Some(surface) =
                            this.composer_terminal_surfaces.get(terminal_id.as_str())
                        {
                            surface.update(cx, |surface, cx| {
                                surface.replace_embedded_session(session.clone(), cx)
                            });
                        }
                    }
                    Ok(Err(error)) => {
                        this.agent_error = Some(format!(
                            "terminal shell switch failed: {}: {}",
                            error.code, error.message
                        ));
                    }
                    Err(error) => {
                        this.agent_error =
                            Some(format!("terminal shell switch task failed: {error}"));
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(in crate::app) fn prompt_rename_composer_terminal(
        &mut self,
        terminal_id: TerminalId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.has_active_dialog(cx) {
            return;
        }
        let Some(terminal) = self
            .composer_terminals
            .iter()
            .find(|terminal| terminal.id == terminal_id)
            .cloned()
        else {
            return;
        };
        let initial = terminal_tab_title(&terminal, &self.ui_state.terminal_tab_titles);
        let terminal_name_placeholder = locale::text("Terminal name", "终端名称", "終端機名稱");
        let rename_title = locale::text("Rename terminal", "重命名终端", "重新命名終端機");
        let cancel_label = locale::text("Cancel", "取消", "取消");
        let rename_label = locale::text("Rename", "重命名", "重新命名");
        let entity = cx.weak_entity();
        // Keep the input outside the dialog builder. A builder is evaluated
        // again on every repaint, so an input created inside one would be
        // replaced — along with its focus handle and its text — while the user
        // types.
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(initial.clone())
                .placeholder(terminal_name_placeholder)
        });
        let input_for_focus = input.clone();
        let selection_end = initial.len();
        window.open_dialog(cx, move |dialog, _window, _cx| {
            let rename_input = input.clone();
            let entity = entity.clone();
            let terminal_id = terminal_id.clone();
            let default_title = terminal.title.clone();
            dialog
                .entrance(gpui_component::dialog::DialogEntrance::FadeSlide)
                .title(rename_title)
                .child(Input::new(&input))
                .footer(
                    DialogFooter::new()
                        .child(
                            DialogClose::new().child(
                                Button::new("cancel-terminal-rename")
                                    .secondary()
                                    .label(cancel_label),
                            ),
                        )
                        .child(
                            DialogAction::new().child(
                                Button::new("confirm-terminal-rename")
                                    .primary()
                                    .label(rename_label),
                            ),
                        ),
                )
                .on_ok(move |_, _, cx| {
                    let title = rename_input.read(cx).value().trim().to_string();
                    if !title.is_empty() {
                        let _ = entity.update(cx, |this, cx| {
                            if title == default_title {
                                this.ui_state
                                    .terminal_tab_titles
                                    .remove(terminal_id.as_str());
                            } else {
                                this.ui_state
                                    .terminal_tab_titles
                                    .insert(terminal_id.as_str().to_string(), title.clone());
                            }
                            this.queue_ui_state();
                            cx.notify();
                        });
                    }
                    true
                })
        });
        // The dialog's focus trap claims focus while it mounts; request the
        // field on the next frame and select the current title so typing
        // replaces it.
        window.on_next_frame(move |window, cx| {
            input_for_focus.update(cx, |input, cx| {
                input.set_selected_range(0..selection_end, cx);
                input.focus(window, cx);
            });
        });
    }

    pub(in crate::app) fn open_local_history_import_dialog(
        &mut self,
        workspace: Option<(String, WorkspaceMode)>,
        initial_search: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.remote_client.is_some()
            && !backend
                .capabilities()
                .agent
                .supports(vibex_backend::BackendOperation::AgentLocalHistory)
        {
            hint_layer::push(
                window,
                hint_notification(
                    NotificationType::Info,
                    locale::text(
                        "This remote runtime does not support scanning CLI history yet. Upgrade the remote runtime to enable history import.",
                        "当前远程运行时版本暂不支持扫描历史会话，请升级远程运行时后再导入。",
                        "目前遠端執行階段版本暫不支援掃描歷史工作階段，請升級遠端執行階段後再匯入。",
                    ),
                ),
                cx,
            );
            return;
        }
        if window.has_active_dialog(cx) {
            return;
        }
        let locale_mode = self.ui_state.appearance.locale;
        let focus_workspace = workspace.as_ref().map(|(root, _)| root.clone());
        let workbench = cx.weak_entity();
        let dialog_view: Entity<LocalHistoryImportDialog> = cx.new(|cx| {
            LocalHistoryImportDialog::new(
                Some(backend),
                workbench.clone(),
                focus_workspace.clone(),
                initial_search.clone(),
                locale_mode,
                window,
                cx,
            )
        });
        let title = self.strings().sidebar_import_sessions.to_string();
        let viewport = window.viewport_size();
        let dialog_width = (f32::from(viewport.width) - 32.0).clamp(280.0, 760.0);
        // The picker body scrolls internally via its own tracked handle, while
        // the action bar lives in the dialog footer slot, fixed below it.
        let dialog_height = (f32::from(viewport.height) - 32.0).clamp(1.0, 672.0);
        let dialog_entity = dialog_view.downgrade();
        window.open_dialog(cx, move |dialog, _, cx| {
            let is_dark = cx.theme().is_dark();
            let popover = theme::semantic_color("popover", is_dark);
            let popover_foreground = theme::semantic_color("popover-foreground", is_dark);
            // Rebuilt on every dialog render so the footer always reflects
            // the picker's live selection/pending state.
            let footer = dialog_entity
                .update(cx, |picker, cx| picker.render_footer(cx).into_any_element())
                .unwrap_or_else(|_| div().into_any_element());
            let content_view = dialog_view.clone();
            dialog
                .entrance(gpui_component::dialog::DialogEntrance::FadeSlide)
                .title(title.clone())
                .w(px(dialog_width))
                .max_w(px(dialog_width))
                .h(px(dialog_height))
                .rounded(px(14.0))
                .bg(popover)
                .text_color(popover_foreground)
                .border_color(popover_foreground.opacity(0.10))
                .overlay(true)
                .overlay_closable(true)
                .on_ok(|_, _, _| false)
                .content(move |content, _, _| {
                    // `min_h_0` + `overflow_hidden` are load-bearing: the dialog
                    // content column is a `flex_1` item without a minimum, so
                    // taffy would otherwise grow it to its min-content height
                    // (the full session list), clip the overflow inside the
                    // dialog, and leave the bottom rows unreachable even with
                    // the list's own scrollbar bottomed out.
                    content
                        .min_h_0()
                        .overflow_hidden()
                        .pt(px(4.0))
                        .child(content_view.clone())
                })
                .footer(footer)
        });
        cx.notify();
    }

    pub(crate) fn complete_local_history_import(
        &mut self,
        session_id: Option<VibexSessionId>,
        cx: &mut Context<Self>,
    ) {
        if let Some(session_id) = session_id {
            self.selected_session_id = Some(session_id);
        }
        self.load_agent_overview(cx);
        cx.notify();
    }

    pub(in crate::app) fn reset_new_session_project_menu(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.new_session_project_menu_close_task = None;
        self.new_session_project_menu_open = false;
        self.new_session_project_menu_mounted = false;
        self.new_session_project_search
            .update(cx, |input, cx| input.set_value("", window, cx));
    }

    pub(in crate::app) fn set_new_session_project_menu_open(
        &mut self,
        open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.new_session_project_menu_close_task = None;
        self.new_session_project_menu_open = open;
        if open {
            self.new_session_project_menu_mounted = true;
            self.new_session_project_menu_focus.focus(window, cx);
        } else if self.ui_state.appearance.reduced_motion {
            self.new_session_project_menu_mounted = false;
        } else if self.new_session_project_menu_mounted {
            self.new_session_project_menu_close_task = Some(cx.spawn(async move |entity, cx| {
                cx.background_executor()
                    .timer(NEW_SESSION_PROJECT_MENU_TRANSITION_DURATION)
                    .await;
                let _ = entity.update(cx, |this, cx| {
                    this.new_session_project_menu_close_task = None;
                    if !this.new_session_project_menu_open {
                        this.new_session_project_menu_mounted = false;
                        cx.notify();
                    }
                });
            }));
        }
        cx.notify();
    }

    pub(in crate::app) fn open_new_project_session(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_new_session(None, window, cx);
        if self.new_session_open {
            self.set_new_session_project_menu_open(true, window, cx);
        }
    }

    pub(in crate::app) fn choose_project_for_new_session(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sidebar_picker_task.is_some() || self.agent_action_pending {
            return;
        }
        if !self.new_session_open {
            self.open_new_session(None, window, cx);
        }
        self.set_new_session_project_menu_open(false, window, cx);
        self.open_project_directory_picker(window, cx);
    }

    /// Opens the in-app folder browser used to pick a project directory for
    /// a new session. The picker only resolves a path; the workspace is
    /// opened by [`Self::open_picked_project_workspace`] once the user
    /// confirms.
    pub(in crate::app) fn open_project_directory_picker(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.has_active_dialog(cx) {
            return;
        }
        let locale_mode = self.ui_state.appearance.locale;
        let workbench = cx.weak_entity();
        // A paired authority owns the directories an Agent can run in, so the
        // picker browses the runtime instead of this machine. An authority
        // that predates the browse capability keeps the local picker.
        let source = match &self.backend {
            Some(backend)
                if self.remote_client.is_some()
                    && backend
                        .capabilities()
                        .workspace
                        .supports(BackendOperation::WorkspaceBrowseDirectories) =>
            {
                DirectoryBrowseTarget::Authority(backend.clone())
            }
            _ => DirectoryBrowseTarget::Local,
        };
        let remote = source.is_authority();
        // Start at the selected project's root when there is one, so the
        // common "sibling of the current project" case is one step away. A
        // remote root is only known to exist on the authority, which answers
        // the first listing either way, so it is never pre-checked here.
        let initial_dir = {
            let project_root = self.new_session_workspace.project_root.trim();
            (!project_root.is_empty() && (remote || Path::new(project_root).is_dir()))
                .then(|| PathBuf::from(project_root))
        };
        let on_pick: DirectoryPickHandler = Arc::new(move |root_path, window, cx| {
            workbench
                .update(cx, |workbench, cx| {
                    workbench.open_picked_project_workspace(root_path, window, cx);
                })
                .is_ok()
        });
        // The picker repaints its own stars; the workbench owns the preference,
        // so every star lands in the persisted UI state.
        let favorites = self.ui_state.workbench.favorite_project_directories.clone();
        let favorites_workbench = cx.weak_entity();
        let on_favorites_change: DirectoryFavoritesHandler = Arc::new(move |favorites, cx| {
            let _ = favorites_workbench.update(cx, |workbench, cx| {
                workbench.set_favorite_project_directories(favorites, cx);
            });
        });
        let dialog_view: Entity<DirectoryPickerDialog> = cx.new(|cx| {
            DirectoryPickerDialog::new(
                locale_mode,
                initial_dir,
                favorites,
                source,
                on_pick,
                on_favorites_change,
                window,
                cx,
            )
        });
        let title = locale::text("Choose project directory", "选择项目目录", "選擇專案目錄");
        let viewport = window.viewport_size();
        let dialog_width = (f32::from(viewport.width) - 48.0).clamp(420.0, 640.0);
        let dialog_height = (f32::from(viewport.height) - 48.0).clamp(1.0, 520.0);
        let dialog_entity = dialog_view.downgrade();
        window.open_dialog(cx, move |dialog, _, cx| {
            let is_dark = cx.theme().is_dark();
            let popover = theme::semantic_color("popover", is_dark);
            let popover_foreground = theme::semantic_color("popover-foreground", is_dark);
            // Rebuilt on every dialog render so the footer always reflects
            // the picker's live browse position.
            let footer = dialog_entity
                .update(cx, |picker, cx| picker.render_footer(cx).into_any_element())
                .unwrap_or_else(|_| div().into_any_element());
            let content_view = dialog_view.clone();
            dialog
                .entrance(gpui_component::dialog::DialogEntrance::FadeSlide)
                .title(title)
                .w(px(dialog_width))
                .max_w(px(dialog_width))
                .h(px(dialog_height))
                .rounded(px(14.0))
                .bg(popover)
                .text_color(popover_foreground)
                .border_color(popover_foreground.opacity(0.10))
                // The picker owns Enter/Escape through its own key handler;
                // the dialog defaults would confirm on every propagated
                // keystroke before the browser sees it.
                .keyboard(false)
                .on_ok(|_, _, _| false)
                .overlay(true)
                .overlay_closable(true)
                .content(move |content, _, _| {
                    // `min_h_0` + `overflow_hidden` keep the dialog content
                    // column from growing to its min-content height, the
                    // same load-bearing combo the session importer uses.
                    content
                        .min_h_0()
                        .overflow_hidden()
                        .pt(px(4.0))
                        .child(content_view.clone())
                })
                .footer(footer)
        });
        cx.notify();
    }

    pub(in crate::app) fn open_picked_project_workspace(
        &mut self,
        root_path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            self.new_session_error = Some("Local backend is not ready".into());
            cx.notify();
            return;
        };
        if !self.new_session_open {
            self.open_new_session(None, window, cx);
        }
        let entity = cx.weak_entity();
        let picker = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .workspace()
                .open_workspace(
                    MutationRequest::new(OpenWorkspaceRequest {
                        root_path,
                        mode: Some(WorkspaceMode::CurrentCheckout),
                    })
                    .with_idempotency_key(format!(
                        "new-session-open-workspace:{}",
                        RequestId::new()
                    )),
                )
                .await
                .map(Some)
        });
        self.sidebar_picker_task = Some(cx.spawn_in(window, async move |_, cx| {
            let outcome = picker.await;
            let _ = entity.update_in(cx, |this, window, cx| {
                this.sidebar_picker_task = None;
                match outcome {
                    Ok(Ok(Some(summary))) => {
                        let project_id = summary.project.id.clone();
                        let is_new_project = this
                            .workspaces
                            .iter()
                            .all(|(project, _)| project.id != project_id);
                        // A new project gets a name-matched or random logo and an
                        // accent colour so neighbouring rows differ at a glance.
                        // The temporary session project is left alone: its own
                        // default is already meaningful, and a stored pick would
                        // outrank it forever.
                        if is_new_project && !summary.project.is_temporary() {
                            this.store_sidebar_project_appearance(
                                project_id.as_str().to_string(),
                                SidebarProjectAppearance {
                                    logo: sidebar_project_logo_for_new_project(
                                        &project_id,
                                        &summary.project.name,
                                    ),
                                    color: sidebar_project_logo_color_for_new_project(&project_id),
                                    custom_logo_file: None,
                                },
                                cx,
                            );
                        }
                        this.workspaces
                            .retain(|(_, workspace)| workspace.id != summary.workspace.id);
                        this.workspaces.push((summary.project, summary.workspace));
                        this.reconcile_sidebar_state();
                        this.select_new_session_target(
                            NewSessionOpenTarget::Project(project_id),
                            window,
                            cx,
                        );
                        this.new_session_project_search
                            .update(cx, |input, cx| input.set_value("", window, cx));
                        this.refresh_workspace_contexts(cx);
                        this.notify_forge_hub_workspaces_changed(cx);
                    }
                    Ok(Ok(None)) => {}
                    Ok(Err(error)) => {
                        this.new_session_error = Some(format!("{}: {}", error.code, error.message));
                    }
                    Err(error) => {
                        this.new_session_error = Some(format!("project selection failed: {error}"));
                    }
                }
                this.new_session_input
                    .update(cx, |input, cx| input.focus(window, cx));
                cx.notify();
            });
        }));
    }

    /// Replaces the starred project directories the directory picker offers as
    /// quick locations. The picker has already repainted its own stars; this
    /// only records the preference so the next picker opens with it.
    pub(in crate::app) fn set_favorite_project_directories(
        &mut self,
        favorites: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        if self.ui_state.workbench.favorite_project_directories == favorites {
            return;
        }
        self.ui_state.workbench.favorite_project_directories = favorites;
        self.queue_ui_state();
        cx.notify();
    }

    pub(in crate::app) fn resolve_permission(
        &mut self,
        session_id: VibexSessionId,
        request_id: String,
        response: PermissionResponseKind,
        provider_resolution_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.agent_action_pending {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Ok(request_id) = RequestId::parse(request_id) else {
            return;
        };
        self.agent_action_pending = true;
        let generation = self.session_generation;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .agent()
                .resolve_permission(MutationRequest::new(ResolvePermissionRequest {
                    session_id: session_id.clone(),
                    request_id: request_id.clone(),
                    resolution: PermissionResolution {
                        request_id,
                        session_id,
                        response,
                        responder_device_id: None,
                        provider_resolution_id,
                        note: None,
                        resolved_at_ms: unix_timestamp_ms(),
                        // A person pressed the card in this window.
                        responder: Some(vibex_core::ApprovalResponder::Human),
                    },
                }))
                .await
        });
        self.agent_action_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.agent_action_pending = false;
                    if this.session_generation != generation {
                        return;
                    }
                    if let Ok(Err(error)) = outcome {
                        this.agent_error = Some(format!("{}: {}", error.code, error.message));
                    }
                    cx.notify();
                });
            },
        ));
    }

    pub(in crate::app) fn elicitation_input_key(request_id: &str, field_id: &str) -> String {
        format!("{request_id}:{field_id}")
    }

    /// Drops the elicitation form state of the given sessions.
    ///
    /// Called when sessions are removed, for the same reason composer drafts
    /// are: state parked for a conversation that no longer exists can never be
    /// shown again.
    pub(in crate::app) fn forget_elicitation_forms(&mut self, session_ids: &BTreeSet<String>) {
        self.elicitation
            .form_sessions
            .retain(|_, session_id| !session_ids.contains(session_id.as_str()));
        let sessions = &self.elicitation.form_sessions;
        self.elicitation
            .drafts
            .retain(|request_id, _| sessions.contains_key(request_id));
        self.elicitation.inputs.retain(|key, _| {
            key.split_once(':')
                .is_some_and(|(request_id, _)| sessions.contains_key(request_id))
        });
    }

    /// Drops elicitation form state that can no longer be answered.
    ///
    /// A form belongs to the session whose Agent asked the question, not to the
    /// timeline that happens to be borrowed for rendering. Switching sessions —
    /// or rendering a session group pane whose view is not the focused one —
    /// therefore leaves every pending form alone: the chosen options and the
    /// typed text are an answer the user has not sent yet, and losing them on
    /// navigation is exactly the bug this guards. A form is dropped only when
    /// its request is settled (a resolution for it is visible in the borrowed
    /// timeline) or when its session is gone.
    pub(in crate::app) fn prune_elicitation_forms(&mut self, cx: &App) {
        if self.elicitation.form_sessions.is_empty()
            && self.elicitation.drafts.is_empty()
            && self.elicitation.inputs.is_empty()
        {
            return;
        }
        let mut settled = BTreeSet::new();
        for item in &self.timeline.items {
            if let TimelinePayload::ElicitationResolution(resolution) = &item.payload {
                settled.insert(resolution.request_id.to_string());
            }
        }
        // Mirrors [`Self::registered_session`]: a delegated child that only
        // lives in the tree still owns the forms raised in its timeline.
        let live_sessions = self
            .sessions
            .iter()
            .map(|session| session.id.as_str().to_string())
            .chain(self.delegated_sessions.keys().cloned())
            .chain(self.delegated_tree.keys().cloned())
            .collect::<BTreeSet<_>>();
        self.elicitation
            .form_sessions
            .retain(|request_id, session_id| {
                !settled.contains(request_id) && live_sessions.contains(session_id.as_str())
            });
        let sessions = &self.elicitation.form_sessions;
        self.elicitation
            .drafts
            .retain(|request_id, _| sessions.contains_key(request_id));
        self.elicitation.inputs.retain(|key, _| {
            key.split_once(':')
                .is_some_and(|(request_id, _)| sessions.contains_key(request_id))
        });
        self.remember_elicitation_typing(cx);
    }

    /// Copies live textarea values into their drafts.
    ///
    /// The textarea holds what the user typed; the draft is what survives a
    /// view swap. Mirroring the two on every focused render keeps the draft
    /// truthful, so an input that is rebuilt for any reason — or a resolution
    /// that is validated later — reads the text the user actually wrote
    /// instead of the value the form was created with.
    pub(in crate::app) fn remember_elicitation_typing(&mut self, cx: &App) {
        let typing = self
            .elicitation
            .inputs
            .iter()
            .map(|(key, input)| (key.clone(), input.read(cx).value()))
            .collect::<Vec<_>>();
        for (key, value) in typing {
            let Some((request_id, field_id)) = key.split_once(':') else {
                continue;
            };
            let Some(draft) = self.elicitation.drafts.get_mut(request_id) else {
                continue;
            };
            if draft.text(field_id) != Some(value.as_ref()) {
                draft.set_text(field_id.to_string(), value.as_ref().to_string());
            }
        }
    }

    pub(in crate::app) fn ensure_elicitation_form(
        &mut self,
        request: &ElicitationRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.elicitation
            .form_sessions
            .entry(request.id.to_string())
            .or_insert_with(|| request.session_id.clone());
        self.elicitation
            .drafts
            .entry(request.id.to_string())
            .or_insert_with(|| ElicitationFormDraft::from_request(request));
        for field in &request.fields {
            let uses_input = matches!(
                &field.kind,
                ElicitationFieldKind::Text { options, .. } if options.is_empty()
            ) || matches!(
                &field.kind,
                ElicitationFieldKind::Number { .. } | ElicitationFieldKind::Integer { .. }
            );
            if !uses_input {
                continue;
            }
            let key = Self::elicitation_input_key(request.id.as_str(), &field.id);
            if self.elicitation.inputs.contains_key(&key) {
                continue;
            }
            let initial_value = self
                .elicitation
                .drafts
                .get(request.id.as_str())
                .and_then(|draft| draft.text(&field.id))
                .unwrap_or_default()
                .to_string();
            let placeholder = field.title.clone();
            let input = cx.new(|cx| {
                let mut input = InputState::new(window, cx).placeholder(placeholder);
                if !initial_value.is_empty() {
                    input.set_value(initial_value, window, cx);
                }
                input
            });
            self.elicitation.inputs.insert(key, input);
        }
    }

    pub(in crate::app) fn resolve_elicitation(
        &mut self,
        request: ElicitationRequest,
        action: ElicitationResolutionAction,
        cx: &mut Context<Self>,
    ) {
        if self.agent_action_pending {
            return;
        }
        // Elicitation resolution is an authoritative session mutation, so it
        // rides the backend facade. The local runtime used to own this path,
        // which made the Approve/Decline controls silently inert whenever the
        // workbench was paired with a remote runtime.
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let request_id = request.id.to_string();
        let text_values = request
            .fields
            .iter()
            .filter_map(|field| {
                let key = Self::elicitation_input_key(request.id.as_str(), &field.id);
                self.elicitation
                    .inputs
                    .get(&key)
                    .map(|input| (field.id.clone(), input.read(cx).value().to_string()))
            })
            .collect::<Vec<_>>();
        let draft = self
            .elicitation
            .drafts
            .entry(request_id.clone())
            .or_insert_with(|| ElicitationFormDraft::from_request(&request));
        for (field_id, value) in text_values {
            if request
                .fields
                .iter()
                .find(|field| field.id == field_id)
                .is_some_and(|field| field.required || !value.is_empty())
            {
                draft.set_text(field_id, value);
            } else {
                draft.values.remove(&field_id);
            }
        }
        let resolution = match draft.resolve_request(&request, action, unix_timestamp_ms()) {
            Ok(request) => request,
            Err(error) => {
                self.agent_error = Some(format!("{}: {}", error.code, error.message));
                cx.notify();
                return;
            }
        };
        self.agent_action_pending = true;
        let generation = self.session_generation;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .agent()
                .resolve_elicitation(MutationRequest::new(resolution))
                .await
        });
        self.agent_action_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.agent_action_pending = false;
                    if this.session_generation != generation {
                        return;
                    }
                    match outcome {
                        Ok(Ok(_)) => {
                            this.elicitation.drafts.remove(&request_id);
                            let prefix = format!("{request_id}:");
                            this.elicitation
                                .inputs
                                .retain(|key, _| !key.starts_with(&prefix));
                        }
                        Ok(Err(error)) => {
                            this.agent_error = Some(format!("{}: {}", error.code, error.message));
                        }
                        Err(error) => {
                            this.agent_error = Some(format!("elicitation failed: {error}"));
                        }
                    }
                    cx.notify();
                });
            },
        ));
    }

    pub(in crate::app) fn interrupt_session(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.interrupt_session_with_queue_behavior(
            ComposerQueueInterruptBehavior::Pause,
            window,
            cx,
        );
    }

    pub(in crate::app) fn interrupt_session_with_queue_behavior(
        &mut self,
        queue_behavior: ComposerQueueInterruptBehavior,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session_id) = self.view_session_id.clone() else {
            return;
        };
        self.interrupt_session_by_id_with_queue_behavior(session_id, queue_behavior, window, cx);
    }

    pub(in crate::app) fn interrupt_session_by_id_with_queue_behavior(
        &mut self,
        session_id: VibexSessionId,
        queue_behavior: ComposerQueueInterruptBehavior,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_selected = self.selected_session_id.as_ref() == Some(&session_id);
        if is_selected
            && queue_behavior == ComposerQueueInterruptBehavior::Pause
            && self.agent_action_pending
        {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if !self
            .in_flight_interrupt_sessions
            .insert(session_id.as_str().to_string())
        {
            return;
        }
        // An explicit user interrupt holds back the continuation that would
        // have followed the stopped turn. It is not a cancel: the session's
        // auto-continue preference stays on, and it is not a persisted
        // suspension either — that belongs to the reader's own pause. It is
        // persisted, though, so a relaunch cannot continue the stopped turn.
        self.pause_next_auto_continue(&session_id, cx);
        self.notification_suppressed_session_ids
            .insert(session_id.as_str().to_string());
        let has_queued_messages = self
            .composer_queue
            .iter()
            .any(|message| message.session_id == session_id);
        let turn_was_locally_pending = self.session_turn_pending(&session_id);
        match queue_behavior {
            ComposerQueueInterruptBehavior::Pause if has_queued_messages => {
                // An explicit user interrupt supersedes any transient edit hold
                // so the queue remains paused even after the editor closes.
                self.composer_queue_edit_paused_session_ids
                    .remove(session_id.as_str());
                self.composer_queue_paused_session_ids
                    .insert(session_id.as_str().to_string());
                if turn_was_locally_pending {
                    self.composer_queue_interrupted_session_ids
                        .insert(session_id.as_str().to_string());
                }
                self.enqueue_remote_queue_mutation(
                    vibex_core::RemoteSidebarOrganizationMutation::SetQueuePaused {
                        session_id: session_id.as_str().to_string(),
                        paused: true,
                    },
                    cx,
                );
            }
            ComposerQueueInterruptBehavior::Steer => {
                // The send-now gesture armed the steering intent itself, and
                // the hold the rest of the queue waits under stays untouched:
                // an explicit send is about one message, not about releasing
                // the entries it jumped.
            }
            ComposerQueueInterruptBehavior::Pause => {}
        }
        if let Some(cancel) = self
            .pending_initial_turn_interrupts
            .get(session_id.as_str())
        {
            if cancel.send(true).is_ok() {
                // The initial session task owns the durable submission and will
                // invoke AgentManager::interrupt after that fence exists.
                self.in_flight_interrupt_sessions
                    .remove(session_id.as_str());
                if is_selected && !self.agent_action_pending {
                    self.agent_action_pending = true;
                    self.agent_error = None;
                    self.pending_initial_turn_interrupt_locks
                        .insert(session_id.as_str().to_string());
                }
                cx.notify();
                return;
            }
            self.pending_initial_turn_interrupts
                .remove(session_id.as_str());
            if self
                .pending_initial_turn_interrupt_locks
                .remove(session_id.as_str())
            {
                self.release_initial_turn_interrupt_lock(true);
            }
        }
        let took_action_lock = is_selected && !self.agent_action_pending;
        if took_action_lock {
            self.agent_action_pending = true;
            self.agent_error = None;
        }
        let authority_generation = self.authority_generation;
        let generation = self.session_generation;
        let turn_generation = self.session_turn_generation(&session_id);
        let interrupted_session_id = session_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .agent()
                .interrupt(MutationRequest::new(session_id.clone()))
                .await
                .map_err(crate::app::remote_error_into_vibex)?;
            Ok::<_, vibex_core::VibexError>(backend.agent().open_session(session_id).await.ok())
        });
        cx.spawn_in(window, async move |entity: WeakEntity<Self>, cx| {
            let outcome = runner.await;
            let _ = entity.update_in(cx, |this, window, cx| {
                if this.authority_generation != authority_generation {
                    return;
                }
                this.in_flight_interrupt_sessions
                    .remove(interrupted_session_id.as_str());
                let turn_is_current =
                    this.session_turn_generation(&interrupted_session_id) == turn_generation;
                if turn_is_current && let Ok(Ok(session)) = &outcome {
                    if let Some(session) = session {
                        this.upsert_session_snapshot(session.clone());
                    }
                    this.reconcile_sidebar_state();
                    if !turn_was_locally_pending {
                        this.set_session_turn_pending(&interrupted_session_id, false);
                    }
                    this.publish_sidebar_invalidation();
                    this.sync_auto_continue_for_session(&interrupted_session_id, cx);
                }
                if took_action_lock {
                    this.agent_action_pending = false;
                }
                let view_moved = this.session_generation != generation
                    || this.selected_session_id.as_ref() != Some(&interrupted_session_id);
                if !turn_is_current {
                    cx.notify();
                    return;
                }
                match &outcome {
                    Ok(Ok(_)) => {
                        // The interrupt's own open-session snapshot is the
                        // evidence the turn is really over. While the
                        // session still holds a turn — locally armed or not
                        // settled yet — the send-now hand-over waits:
                        // dispatching into that turn would only park the
                        // message behind it, and the reader's next stop
                        // would release it again as a turn of its own. The
                        // intent stays armed and the settled queue
                        // re-evaluation spends it.
                        if queue_behavior == ComposerQueueInterruptBehavior::Steer
                            && !this.composer_queue_handover_must_wait(&interrupted_session_id)
                        {
                            if let Some(message_id) = this
                                .composer_queue_steering_dispatches
                                .remove(interrupted_session_id.as_str())
                            {
                                this.dispatch_explicit_queue_message(
                                    message_id,
                                    ComposerQueueDispatchBehavior::AfterInterrupt,
                                    window,
                                    cx,
                                );
                            }
                        } else if queue_behavior == ComposerQueueInterruptBehavior::Steer {
                            this.mark_composer_queue_for_recheck(&interrupted_session_id);
                            this.schedule_composer_queue_flush(cx);
                        }
                    }
                    Ok(Err(error)) => {
                        if !view_moved {
                            this.agent_error = Some(format!("{}: {}", error.code, error.message));
                        }
                        this.notification_suppressed_session_ids
                            .remove(interrupted_session_id.as_str());
                        this.composer_queue_interrupted_session_ids
                            .remove(interrupted_session_id.as_str());
                        if queue_behavior == ComposerQueueInterruptBehavior::Steer {
                            // The send never happened: drop the intent and
                            // leave the queue's own hold as it was.
                            this.composer_queue_steering_dispatches
                                .remove(interrupted_session_id.as_str());
                        }
                    }
                    Err(error) => {
                        if !view_moved {
                            this.agent_error = Some(format!("Agent interrupt failed: {error}"));
                        }
                        this.notification_suppressed_session_ids
                            .remove(interrupted_session_id.as_str());
                        this.composer_queue_interrupted_session_ids
                            .remove(interrupted_session_id.as_str());
                        if queue_behavior == ComposerQueueInterruptBehavior::Steer {
                            this.composer_queue_steering_dispatches
                                .remove(interrupted_session_id.as_str());
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Sends a queued message into the running turn through the Agent's native
    /// steering path. Falls back to the universal interrupt + resend path when
    /// the turn ended first or the native request fails.
    pub(in crate::app) fn native_steer_composer_queue_message(
        &mut self,
        message_id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(message) = self
            .composer_queue
            .iter()
            .find(|message| message.id == message_id)
            .cloned()
        else {
            return;
        };
        let session_id = message.session_id.clone();
        let Some(backend) = self.backend.clone() else {
            self.steer_composer_queue_message(message_id, window, cx);
            return;
        };
        if !message.mentions.is_empty()
            || message.command_invocation.is_some()
            || !self.agent_session_is_active(&session_id)
        {
            self.steer_composer_queue_message(message_id, window, cx);
            return;
        }
        if self
            .in_flight_interrupt_sessions
            .contains(session_id.as_str())
            || self.in_flight_native_steer_for_session(&session_id)
            || self
                .in_flight_native_steer_message_ids
                .contains_key(&message_id)
        {
            return;
        }
        self.in_flight_native_steer_message_ids
            .insert(message_id, session_id.clone());
        if let Some(queued) = self
            .composer_queue
            .iter_mut()
            .find(|queued| queued.id == message_id)
        {
            queued.scheduled_at_ms = None;
        }
        // Steering one message into the running turn says nothing about the
        // queue's own hold: the pause the reader installed keeps holding the
        // entries behind this one.
        let after_sequence = self.session_view_end_sequence(&session_id).unwrap_or(0);
        let optimistic_item_id = TimelineItemId::new();
        self.install_optimistic_user_message(OptimisticUserMessage {
            mentions: message.mentions.clone(),
            session_id: session_id.clone(),
            // Steering injects into a live turn and mints no durable
            // submission, so this row is not one a status row can recover.
            message_idempotency_key: None,
            item_id: optimistic_item_id.clone(),
            after_sequence,
            submitted_at_ms: unix_timestamp_ms(),
            text: message.text.clone(),
            attachments: message.attachments.clone(),
            provenance: vibex_core::MessageProvenance::HumanInput,
        });
        let is_selected = self.selected_session_id.as_ref() == Some(&session_id);
        let took_action_lock = is_selected && !self.agent_action_pending;
        if took_action_lock {
            self.agent_action_pending = true;
            self.agent_error = None;
        }
        let authority_generation = self.authority_generation;
        let request = SteerAgentMessageRequest {
            session_id: session_id.clone(),
            text: message.text.clone(),
            attachments: message.attachments.clone(),
            correlation_id: None,
            prompt_context: None,
            provenance: vibex_core::MessageProvenance::HumanInput,
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .agent()
                .steer_message(MutationRequest::new(request))
                .await
                .map_err(crate::app::remote_error_into_vibex)
        });
        cx.spawn_in(window, async move |entity: WeakEntity<Self>, cx| {
            let outcome = runner.await;
            let _ = entity.update_in(cx, |this, window, cx| {
                if this.authority_generation != authority_generation {
                    return;
                }
                this.in_flight_native_steer_message_ids.remove(&message_id);
                if took_action_lock {
                    this.agent_action_pending = false;
                }
                let injected = matches!(
                    &outcome,
                    Ok(Ok(result)) if result.outcome == SteerMessageOutcome::Injected
                );
                if injected {
                    this.mark_optimistic_user_message_settled_by_item_id(
                        &session_id,
                        &optimistic_item_id,
                    );
                    this.native_steering_supported_session_ids
                        .insert(session_id.as_str().to_string());
                    this.native_steering_unsupported_session_ids
                        .remove(session_id.as_str());
                    this.composer_queue.retain(|queued| queued.id != message_id);
                    this.composer_queue_synced_remote_message_ids
                        .remove(&message_id);
                    if this.remote_client.is_some() {
                        this.enqueue_remote_queue_mutation(
                            vibex_core::RemoteSidebarOrganizationMutation::RemoveQueuedSend {
                                session_id: session_id.as_str().to_string(),
                                message_id,
                            },
                            cx,
                        );
                    }
                    this.clear_empty_composer_queue_pause(session_id.as_str());
                    this.set_session_turn_pending(&session_id, true);
                    // The adapter answered `Injected`: the message joined a
                    // turn the authority is running, so that turn's settle
                    // is the only answer this flag can get — no submission
                    // of ours owns it.
                    this.reconcile_sidebar_state();
                    this.publish_sidebar_invalidation();
                    this.composer_queue_changed();
                    cx.notify();
                    return;
                }
                if matches!(
                    &outcome,
                    Ok(Err(error))
                        if matches!(
                            error.code.as_str(),
                            "provider_steering_unsupported"
                                | "acp_steering_unsupported"
                                | "agent_steering_unavailable"
                        )
                ) {
                    this.native_steering_supported_session_ids
                        .remove(session_id.as_str());
                    this.native_steering_unsupported_session_ids
                        .insert(session_id.as_str().to_string());
                }
                this.discard_optimistic_user_message_by_item_id(&session_id, &optimistic_item_id);
                let still_queued = this
                    .composer_queue
                    .iter()
                    .any(|queued| queued.id == message_id);
                // `PromptRequired` and transport failures keep the
                // universal cancel + resend fallback, which owns idle
                // dispatch and pause state.
                this.steer_composer_queue_message(message_id, window, cx);
                if !still_queued {
                    this.maybe_dispatch_next_composer_queue_message(
                        Some(&session_id),
                        ComposerQueueDispatchBehavior::Automatic,
                        window,
                        cx,
                    );
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn continue_session(&mut self, cx: &mut Context<Self>) {
        let Some(session_id) = self.selected_session_id.clone() else {
            return;
        };
        self.continue_session_by_id(session_id, None, cx);
    }

    pub(in crate::app) fn continue_session_by_id(
        &mut self,
        session_id: VibexSessionId,
        expected_turn_updated_at_ms: Option<i64>,
        cx: &mut Context<Self>,
    ) {
        if self.agent_action_pending || self.session_turn_pending(&session_id) {
            return;
        }
        let Some((session_state, turn_updated_at_ms)) = self
            .registered_session(session_id.as_str())
            .map(|session| (session.state, session.updated_at_ms))
        else {
            return;
        };
        let latest_turn_ended_normally = self
            .cached_auto_continue_turn_status(&session_id, turn_updated_at_ms)
            .and_then(|status| status.ended_normally);
        if !agent_session_turn_requires_continuation(session_state, latest_turn_ended_normally) {
            return;
        }
        if expected_turn_updated_at_ms.is_some_and(|expected| expected != turn_updated_at_ms) {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let is_automatic = expected_turn_updated_at_ms.is_some();
        self.cancel_auto_continue_countdown(&session_id);
        self.auto_continue_handled_turns
            .insert(session_id.as_str().to_string(), turn_updated_at_ms);
        self.notification_suppressed_session_ids
            .remove(session_id.as_str());
        self.set_session_turn_pending(&session_id, true);
        let turn_generation = self.begin_session_turn_generation(&session_id);
        // An explicit manual continuation is also a user reactivation.
        if !is_automatic {
            self.auto_continue_failure_states
                .remove(session_id.as_str());
        }
        if self.auto_continue_enabled(&session_id) {
            self.resume_auto_continue(&session_id, cx);
        }
        if self.view_session_id.as_ref() == Some(&session_id) {
            self.agent_error = None;
        }
        cx.notify();
        let generation = self.session_generation;
        let continued_session_id = session_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let outcome = backend
                .agent()
                .continue_turn(MutationRequest::new(ContinueAgentTurnRequest {
                    session_id: session_id.clone(),
                    correlation_id: None,
                }))
                .await
                .map(|_| ());
            let session = backend.agent().open_session(session_id.clone()).await.ok();
            (outcome, session)
        });
        cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    if this.session_turn_generation(&continued_session_id) != turn_generation {
                        cx.notify();
                        return;
                    }
                    let timeout_harmless = matches!(
                        &outcome,
                        Ok((Err(error), session))
                            if remote_turn_timeout_is_harmless_for_continue(
                                &error.code,
                                Some(turn_updated_at_ms),
                                session.as_ref(),
                            )
                    );
                    let continuation_completed = matches!(&outcome, Ok((Ok(_), _)))
                        || matches!(
                            &outcome,
                            Ok((Err(_), session))
                                if timeout_harmless
                                    && !session_is_active_after_send(session.as_ref())
                        );
                    if let Ok((_, Some(session))) = &outcome {
                        this.upsert_session_snapshot(session.clone());
                        this.reconcile_sidebar_state();
                    }
                    if continuation_completed {
                        this.auto_continue_failure_states
                            .remove(continued_session_id.as_str());
                    } else if is_automatic {
                        let error_code = match &outcome {
                            Ok((Err(error), _)) => Some(error.code.as_str()),
                            Err(_) => Some("agent_continue_task_failed"),
                            _ => None,
                        };
                        this.auto_continue_failure_states
                            .entry(continued_session_id.as_str().to_string())
                            .or_default()
                            .record_failure(error_code);
                    }
                    this.set_session_turn_pending(&continued_session_id, false);
                    this.sync_auto_continue_for_session(&continued_session_id, cx);
                    this.publish_sidebar_invalidation();
                    if continuation_completed
                        && this
                            .composer_queue
                            .iter()
                            .any(|message| message.session_id == continued_session_id)
                    {
                        // The queue was fenced while the previous turn needed
                        // continuation. Let the next frame dispatch it only
                        // after the continuation has completed successfully.
                        this.composer_queue_ready_after_continuation_session_ids
                            .insert(continued_session_id.as_str().to_string());
                        this.schedule_composer_queue_flush(cx);
                    }
                    if !agent_turn_completion_is_active(
                        this.session_generation,
                        generation,
                        this.selected_session_id.as_ref(),
                        &continued_session_id,
                    ) {
                        cx.notify();
                        return;
                    }
                    match outcome {
                        Ok((Ok(_), _)) => this.refresh_selected_agent_timeline(cx),
                        Ok((Err(_), _)) if timeout_harmless => {
                            this.refresh_selected_agent_timeline(cx);
                        }
                        Ok((Err(error), session)) => {
                            this.report_send_failure(
                                &continued_session_id,
                                Some(turn_updated_at_ms),
                                session.as_ref(),
                                format!("{}: {}", error.code, error.message),
                            );
                        }
                        Err(error) => {
                            this.agent_error = Some(format!("Agent action failed: {error}"));
                        }
                    }
                    cx.notify();
                });
            },
        )
        .detach();
    }

    /// Forks every session of a menu selection, one settled fork at a time.
    ///
    /// A fork owns the window-wide action lock until its runtime settles, so a
    /// selection of several rows is forked through the queue instead of through
    /// parallel requests that would race for that lock.
    pub(in crate::app) fn fork_sessions_at(
        &mut self,
        source_session_ids: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.agent_action_pending || self.fork_session_pending {
            return;
        }
        let queued = source_session_ids
            .iter()
            .filter_map(|session_id| VibexSessionId::parse(session_id.clone()).ok())
            .filter(|session_id| {
                self.registered_session(session_id.as_str()).is_some()
                    && !self
                        .pending_session_deletion_ids
                        .contains(session_id.as_str())
            })
            .collect::<VecDeque<_>>();
        if queued.is_empty() {
            return;
        }
        self.queued_fork_session_ids = queued;
        self.start_queued_fork_session(window, cx);
    }

    /// Starts the next queued fork, if the queue still holds one.
    pub(in crate::app) fn start_queued_fork_session(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A queued row can be gone by the time its turn comes — the batch runs
        // one fork at a time — and a session that no longer exists has nothing
        // to fork.
        while let Some(source_session_id) = self.queued_fork_session_ids.pop_front() {
            if self
                .registered_session(source_session_id.as_str())
                .is_none()
            {
                continue;
            }
            // The settled fork is the task being polled right now, and the next
            // one replaces this handle; releasing it first keeps the drop from
            // cancelling the completion that is still unwinding.
            if let Some(settled) = self.fork_session_task.take() {
                settled.detach();
            }
            self.fork_session_at(
                source_session_id,
                ForkAgentSessionRequest::AT_TIP,
                window,
                cx,
            );
            return;
        }
    }

    /// Forks `source_session_id` at `through_sequence`.
    ///
    /// A timeline row passes its own sequence. A sidebar row has no timeline
    /// position to point at, so its menu passes
    /// [`ForkAgentSessionRequest::AT_TIP`] and the authority resolves the cut.
    pub(in crate::app) fn fork_session_at(
        &mut self,
        source_session_id: VibexSessionId,
        through_sequence: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.agent_action_pending || self.fork_session_pending || through_sequence <= 0 {
            return;
        }
        let Some(runtime) = self.local_authority() else {
            if let Some(backend) = self.backend.clone() {
                self.fork_session_at_remote(
                    backend,
                    source_session_id,
                    through_sequence,
                    window,
                    cx,
                );
            }
            return;
        };
        self.agent_action_pending = true;
        self.fork_session_pending = true;
        self.agent_error = None;
        hint_layer::push(
            window,
            hint_notification(
                NotificationType::Info,
                locale::text(
                    "Creating forked session...",
                    "正在创建分叉会话...",
                    "正在建立分支會話...",
                ),
            )
            .id::<ForkSessionNotification>()
            .autohide(false),
            cx,
        );
        let generation = self.session_generation;
        // Where the user was looking when the fork was asked for. A fork of a
        // row they were not looking at still opens once it exists, as long as
        // they have not navigated away in the meantime.
        let selected_at_request = self.selected_session_id.clone();
        let completion_runtime = runtime.clone();
        let (created_tx, mut created_rx) = mpsc::unbounded_channel();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let manager = runtime.agent().manager();
            let mut created_session_id = None;
            let result = manager
                .fork_session_with_created_callback(
                    ForkAgentSessionRequest {
                        source_session_id,
                        through_sequence,
                        expected_source_end_sequence: None,
                    },
                    |session| {
                        created_session_id = Some(session.id.clone());
                        let _ = created_tx.send(session);
                    },
                )
                .await;
            let persisted_session = if result.is_err() {
                match created_session_id {
                    Some(session_id) => manager.get_session(&session_id).await.ok(),
                    None => None,
                }
            } else {
                None
            };
            (result, persisted_session)
        });
        self.fork_session_task = Some(cx.spawn_in(
            window,
            async move |entity: WeakEntity<Self>, cx| {
                let announced_session_id = match created_rx.recv().await {
                    Some(session) => {
                        let session_id = session.id.clone();
                        let announced_session_id = session_id.clone();
                        let _ = entity.update_in(cx, |this, window, cx| {
                            this.upsert_session_snapshot(session);
                            this.reconcile_sidebar_state();
                            this.publish_sidebar_invalidation();
                            let selection_unchanged = this.session_generation == generation
                                && this.selected_session_id == selected_at_request;
                            if selection_unchanged {
                                this.select_session_with_history(session_id, false, cx);
                            }
                            hint_layer::push(
                                window,
                                hint_notification(
                                    NotificationType::Info,
                                    locale::text(
                                        "Fork created. Preparing its runtime...",
                                        "分叉会话已创建，正在准备运行时...",
                                        "分支會話已建立，正在準備執行環境...",
                                    ),
                                )
                                .id::<ForkSessionNotification>()
                                .autohide(false),
                                cx,
                            );
                            cx.notify();
                        });
                        Some(announced_session_id)
                    }
                    None => None,
                };
                let outcome = runner.await;
                let _ = entity.update_in(cx, |this, window, cx| {
                    this.fork_session_pending = false;
                    // The fork owns the window-wide short action lock until its
                    // runtime settles, and nothing else can take the lock while
                    // it is held. Releasing it must therefore never be fenced to
                    // the announcement or to the session the user is looking at:
                    // the announced path navigates to the forked session, which
                    // bumps `session_generation`, so a fenced release left the
                    // lock set forever and pinned every composer and the
                    // new-session controls in their loading state until restart.
                    this.agent_action_pending = false;
                    match outcome {
                        Ok((Ok(session), _)) => {
                            let session_id = session.id.clone();
                            this.upsert_session_snapshot(session);
                            this.reconcile_sidebar_state();
                            this.publish_sidebar_invalidation();
                            if this.selected_session_id.as_ref() == Some(&session_id) {
                                let generation = this.session_generation;
                                this.load_agent_session_projection(
                                    completion_runtime.clone(),
                                    session_id.clone(),
                                    generation,
                                    cx,
                                );
                                this.start_runtime_heartbeat(
                                    completion_runtime.clone(),
                                    None,
                                    session_id,
                                    generation,
                                    cx,
                                );
                                this.refresh_selected_agent_timeline(cx);
                            }
                            hint_layer::push(
                                window,
                                hint_notification(
                                    NotificationType::Success,
                                    locale::text(
                                        "Forked session is ready",
                                        "分叉会话已就绪",
                                        "分支會話已就緒",
                                    ),
                                )
                                .id::<ForkSessionNotification>(),
                                cx,
                            );
                        }
                        Ok((Err(error), persisted_session)) => {
                            if let Some(session) = persisted_session {
                                this.upsert_session_snapshot(session);
                                this.reconcile_sidebar_state();
                                this.publish_sidebar_invalidation();
                            }
                            if announced_session_id.as_ref().is_some_and(|session_id| {
                                this.selected_session_id.as_ref() == Some(session_id)
                            }) {
                                this.agent_error =
                                    Some(format!("{}: {}", error.code, error.message));
                            }
                            let detail = error.message.trim();
                            let message = if announced_session_id.is_some() {
                                let base = locale::text(
                                    "Fork created, but its runtime could not start",
                                    "分叉会话已创建，但运行时启动失败",
                                    "分支會話已建立，但執行環境啟動失敗",
                                );
                                if detail.is_empty() {
                                    base.to_string()
                                } else {
                                    format!("{base}: {detail}")
                                }
                            } else if error.code == "session_fork_runtime_not_ready" {
                                locale::text(
                                    "Could not create the forked session: runtime switch is still in progress. Please wait or reselect a model and try again",
                                    "无法创建分叉会话：当前会话运行时仍在切换中，请稍候或重新选择模型后重试",
                                    "無法建立分支會話：目前會話執行環境仍在切換中，請稍候或重新選擇模型後再試",
                                )
                                .to_string()
                            } else {
                                let base = locale::text(
                                    "Could not create the forked session",
                                    "无法创建分叉会话",
                                    "無法建立分支會話",
                                );
                                if detail.is_empty() {
                                    base.to_string()
                                } else {
                                    format!("{base}: {detail}")
                                }
                            };
                            hint_layer::push(
                                window,
                                hint_notification(NotificationType::Error, message)
                                    .id::<ForkSessionNotification>()
                                    .autohide(false),
                                cx,
                            );
                        }
                        Err(error) => {
                            if announced_session_id.as_ref().is_some_and(|session_id| {
                                this.selected_session_id.as_ref() == Some(session_id)
                            }) {
                                this.agent_error =
                                    Some(format!("session fork task failed: {error}"));
                            }
                            hint_layer::push(
                                window,
                                hint_notification(
                                    NotificationType::Error,
                                    locale::text(
                                        "Forked session setup was interrupted",
                                        "分叉会话设置已中断",
                                        "分支會話設定已中斷",
                                    ),
                                )
                                .id::<ForkSessionNotification>()
                                .autohide(false),
                                cx,
                            );
                        }
                    }
                    // A batch fork drains one row per settled fork, and the
                    // queue is empty for a single one.
                    this.start_queued_fork_session(window, cx);
                    cx.notify();
                });
            },
        ));
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn begin_inline_user_message_edit(
        &mut self,
        turn_id: String,
        row_id: String,
        source_session_id: VibexSessionId,
        user_sequence: i64,
        expected_source_end_sequence: i64,
        initial: String,
        attachments: Vec<MessageAttachment>,
        mentions: Vec<VibexUseMention>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.agent_action_pending || self.session_turn_pending(&source_session_id) {
            return;
        }
        let measured_turn_id = turn_id.clone();
        let clipboard_bucket = self
            .config
            .as_ref()
            .map(|config| config.home_dir.join("clipboard-attachments"));
        let attachments = attachments
            .into_iter()
            .map(|mut attachment| {
                if attachment
                    .uri
                    .as_deref()
                    .is_some_and(vibex_core::is_data_image_uri)
                    && let Some(path) =
                        message_attachment_image_file(&attachment, clipboard_bucket.as_deref())
                {
                    attachment.uri = Some(format!("file://{}", path.to_string_lossy()));
                }
                attachment
            })
            .collect::<Vec<_>>();
        let (initial, attachments, serial) =
            composer_queue_edit_insertion(&initial, &attachments, self.composer_attachment_serial);
        self.composer_attachment_serial = serial;
        self.inline_user_message_edit = Some(InlineUserMessageEdit {
            turn_id,
            row_id,
            source_session_id,
            user_sequence,
            expected_source_end_sequence,
            attachments,
            geometry: ComposerGeometry::default(),
        });
        self.invalidate_timeline_turn_measurement(&measured_turn_id);
        self.rebuild_timeline_sizes();
        let selection_end = initial.len();
        self.user_message_edit_input.update(cx, move |input, cx| {
            input.set_value(
                composer_content_with_mentions(&initial, &mentions),
                window,
                cx,
            );
            input.set_selected_range(0..selection_end, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    pub(in crate::app) fn cancel_inline_user_message_edit(&mut self, cx: &mut Context<Self>) {
        let Some(edit) = self.inline_user_message_edit.take() else {
            return;
        };
        self.invalidate_timeline_turn_measurement(&edit.turn_id);
        self.rebuild_timeline_sizes();
        cx.notify();
    }

    pub(in crate::app) fn submit_inline_user_message_edit(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.user_message_edit_input.update(cx, |input, cx| {
            EntityInputHandler::marked_text_range(input, window, cx).is_some()
        }) {
            return;
        }
        let Some(edit) = self.inline_user_message_edit.clone() else {
            return;
        };
        if self.agent_action_pending || self.session_turn_pending(&edit.source_session_id) {
            return;
        }
        let raw_text = self.user_message_edit_input.read(cx).value().to_string();
        let (text, attachments) = composer_submission_payload(&raw_text, &edit.attachments);
        if text.trim().is_empty() && attachments.is_empty() {
            return;
        }
        self.replace_latest_user_message(
            edit.source_session_id,
            edit.user_sequence,
            edit.expected_source_end_sequence,
            UserMessagePayload {
                text,
                attachments,
                mentions: composer_mentions(self.user_message_edit_input.read(cx).tokens()),
                delivery: UserMessageDelivery::Prompt,
                provenance: vibex_core::MessageProvenance::HumanInput,
            },
            cx,
        );
    }

    pub(in crate::app) fn replace_latest_user_message(
        &mut self,
        source_session_id: VibexSessionId,
        user_sequence: i64,
        expected_source_end_sequence: i64,
        message: UserMessagePayload,
        cx: &mut Context<Self>,
    ) {
        if self.agent_action_pending
            || self.session_turn_pending(&source_session_id)
            || self.selected_session_id.as_ref() != Some(&source_session_id)
            || user_sequence <= 0
            || expected_source_end_sequence < user_sequence
        {
            return;
        }
        // Rewriting the last user message is an authoritative timeline
        // mutation, so it rides the backend facade. The local runtime used to
        // own this path, which made the inline editor silently inert whenever
        // the workbench was paired with a remote runtime.
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let UserMessagePayload {
            text,
            attachments,
            mentions,
            ..
        } = message;
        let submitted_at_ms = unix_timestamp_ms();
        let replaced_item_id = self
            .timeline
            .items
            .iter()
            .find(|item| {
                item.sequence == user_sequence
                    && matches!(&item.payload, TimelinePayload::UserMessage(_))
            })
            .map(|item| item.id.clone());
        let editing_turn_id = self
            .inline_user_message_edit
            .take()
            .map(|edit| edit.turn_id);
        self.pending_user_message_edit = Some(PendingUserMessageEdit {
            mentions: mentions.clone(),
            source_session_id: source_session_id.clone(),
            user_sequence,
            replaced_item_id,
            submitted_at_ms,
            text: text.clone(),
            attachments: attachments.clone(),
        });
        self.streaming_row_state = None;
        self.set_session_turn_pending(&source_session_id, true);
        let turn_generation = self.begin_session_turn_generation(&source_session_id);
        self.agent_error = None;
        if let Some(turn_id) = editing_turn_id {
            self.invalidate_timeline_turn_measurement(&turn_id);
        }
        self.rebuild_timeline_sizes();
        self.request_timeline_scroll_to_latest();
        cx.notify();
        let generation = self.session_generation;
        let selected_source_session_id = source_session_id.clone();
        let updated_at_ms_before_send = self.session_updated_at_ms(source_session_id.as_str());
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let selection = backend
                .agent()
                .runtime_selection(source_session_id.clone())
                .await;
            let message_idempotency_key = format!(
                "gpui:edit:{}:{user_sequence}:{submitted_at_ms}",
                source_session_id.as_str()
            );
            let outcome = match selection {
                Ok(selection) => {
                    let selection = selection.effective;
                    let reasoning_effort = selection.reasoning_effort.clone();
                    backend
                        .agent()
                        .replace_user_message(MutationRequest::new(ReplaceUserMessagePayload {
                            user_sequence,
                            expected_end_sequence: expected_source_end_sequence,
                            message: SendAgentMessageRequest {
                                session_id: source_session_id.clone(),
                                message_idempotency_key: message_idempotency_key.clone(),
                                desired_runtime: selection,
                                text,
                                attachments,
                                reasoning_effort,
                                correlation_id: None,
                                delivery: UserMessageDelivery::Prompt,
                                prompt_context: None,
                                provenance: vibex_core::MessageProvenance::HumanInput,
                                mentions,
                            },
                        }))
                        .await
                        .map_err(remote_error_into_vibex)
                }
                Err(error) => Err(remote_error_into_vibex(error)),
            };
            let submission = if outcome
                .as_ref()
                .is_err_and(|error| is_remote_rpc_timeout_code(&error.code))
            {
                backend
                    .agent()
                    .agent_message_submission(GetMessageSubmissionRequest {
                        session_id: source_session_id.clone(),
                        message_idempotency_key,
                    })
                    .await
                    .ok()
            } else {
                None
            };
            let session = backend
                .agent()
                .open_session(source_session_id.clone())
                .await
                .ok();
            (outcome, session, submission)
        });
        cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    if this.clear_pending_user_message_edit(
                        &selected_source_session_id,
                        user_sequence,
                        submitted_at_ms,
                    ) && (this.view_session_id.as_ref() == Some(&selected_source_session_id)
                        || this.timeline.session_id.as_ref() == Some(&selected_source_session_id))
                    {
                        this.rebuild_timeline_sizes();
                    }
                    if this.session_turn_generation(&selected_source_session_id) != turn_generation
                    {
                        cx.notify();
                        return;
                    }
                    this.set_session_turn_pending(&selected_source_session_id, false);
                    match outcome {
                        Ok((result, session, submission)) => {
                            if let Err(error) = result
                                && !remote_turn_timeout_is_harmless(
                                    &error.code,
                                    session.as_ref(),
                                    submission.as_ref(),
                                )
                            {
                                this.report_send_failure(
                                    &selected_source_session_id,
                                    updated_at_ms_before_send,
                                    session.as_ref(),
                                    format!("{}: {}", error.code, error.message),
                                );
                            }
                            if let Some(session) = session {
                                this.upsert_session_snapshot(session);
                                this.reconcile_sidebar_state();
                                this.publish_sidebar_invalidation();
                            }
                        }
                        Err(error) => {
                            this.agent_error =
                                Some(format!("edited message submission failed: {error}"));
                        }
                    }
                    if this.session_generation == generation
                        && this.selected_session_id.as_ref() == Some(&selected_source_session_id)
                    {
                        this.refresh_selected_agent_timeline(cx);
                    }
                    cx.notify();
                });
            },
        )
        .detach();
    }

    pub(in crate::app) fn open_new_session(
        &mut self,
        target: Option<NewSessionOpenTarget>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let was_on_new_session_home = !self.bot_shell.bot_mode
            && self.ui_state.workbench.active_tab == "agent"
            && self.new_session_open;
        if self.bot_shell.bot_mode {
            self.bot_shell.bot_mode = false;
            self.bot_shell.nsh_subview = None;
            self.bot_shell.nsh_file_preview = None;
            self.bot_shell.nsh_idle_review_open = false;
            self.pause_bot_nsh_host();
        }
        self.home_arena.update(cx, |arena, cx| arena.close(cx));
        self.cancel_inline_user_message_edit(cx);
        self.reset_new_session_project_menu(window, cx);
        self.dismiss_sidebar_for_navigation();
        let primary_tab_changed = self.ui_state.workbench.active_tab != "agent";
        if primary_tab_changed {
            self.sync_current_navigation_entry();
            self.usage_session_filter = None;
            self.ui_state.workbench.active_tab = "agent".to_string();
            self.queue_ui_state();
        }
        let initialize_draft = !self.new_session_draft_initialized;
        self.new_session_open = true;
        if !was_on_new_session_home {
            self.reset_new_session_right_panels(cx);
        }
        self.new_session_agent_tabs_revealed = None;
        // The session Composer is leaving the screen, so its schedule editor
        // goes with it; keeping the flag would reopen the panel on return.
        self.message_schedule_open = None;
        self.message_schedule_editor = None;
        self.close_prompt_drafts_popover(window, cx);
        // The page is a fresh start every time it is opened, so the input
        // arrives in its compact shape rather than in the reading shape the
        // previous draft left behind.
        self.new_session_expanded = false;
        // A draft that is re-opened starts unowned again; only a folder or
        // group row's new-chat action, or a pane's "New chat here", re-aims
        // it, and it does so after this call.
        self.new_session_folder_id = None;
        self.new_session_group_id = None;
        self.new_session_pane_target = None;
        self.sync_agent_streaming_surface_visibility();
        self.new_session_instance_menu_open = false;
        self.new_session_runtime_menu_open = false;
        self.runtime_choice_menu_open = None;
        self.new_session_runtime_menu_view = ComposerRuntimeMenuView::AuthSource;
        self.new_session_runtime_menu_auth_source = None;
        self.new_session_error = None;
        // A new session starts on the Agent's defaults; the override map is
        // draft state and never survives into the next draft.
        self.new_session_tools = SessionToolSettings::default();
        self.clear_suggestions();
        let explicit_target = target.is_some();
        if initialize_draft {
            self.new_session_attachments.clear();
            self.new_session_command_entry = None;
            self.new_session_schedule = None;
            self.reset_new_session_rephrase();
            let preferred_agent = self
                .ui_state
                .composer
                .fallback_default_runtime_selection()
                .map(|selection| selection.agent_id.clone())
                .or_else(|| {
                    self.selected_runtime_selection()
                        .map(|selection| selection.agent_id)
                })
                .or_else(|| {
                    self.selected_session_id
                        .as_ref()
                        .and_then(|session_id| self.registered_session(session_id.as_str()))
                        .map(|session| session.agent_id.clone())
                })
                .or_else(|| self.new_session_agent_id.clone());
            self.new_session_agent_id =
                default_new_session_agent_id(&self.agent_snapshots, preferred_agent.as_ref());
            self.sync_home_arena_agent(cx);
            let preferred_runtime = self
                .new_session_agent_id
                .as_ref()
                .and_then(|agent_id| self.preferred_new_session_runtime_for_agent(agent_id));
            let selection = self.runtime_catalog.as_ref().and_then(|catalog| {
                let provisional_pending_auth_source = self.runtime_catalog_is_provisional
                    && preferred_runtime.as_ref().is_some_and(|selection| {
                        self.new_session_agent_id.as_ref() == Some(&selection.agent_id)
                            && matches!(
                                selection.auth_source,
                                RuntimeAuthSource::AgentAccount { .. }
                                    | RuntimeAuthSource::ModelRoute { .. }
                            )
                            && !catalog_has_runtime_selection(catalog, selection)
                    });
                if provisional_pending_auth_source {
                    preferred_runtime.clone()
                } else {
                    new_session_runtime_selection_for_agent(
                        catalog,
                        self.new_session_agent_id.as_ref(),
                        preferred_runtime.as_ref(),
                    )
                }
            });
            self.set_new_session_runtime_selection(selection);
            if self.runtime_catalog_is_provisional {
                self.new_session_runtime_selection_provisional =
                    self.new_session_runtime_selection.is_some();
            }
            // The remembered transport is global; the Agent this draft
            // defaults to may not offer it. Reconcile once the draft's
            // selection is known, so the page cannot open on a terminal mode
            // the Agent cannot run. The id is cloned because the check takes
            // `&mut self` for its fallback write.
            let agent_id = self.new_session_agent_id.clone();
            self.reconcile_new_session_transport(agent_id.as_ref());
            self.new_session_input
                .update(cx, |input, cx| input.set_value("", window, cx));
            self.new_session_workspace.clear(
                RequestId::new().to_string(),
                self.new_session_managed_root(),
            );
            self.new_session_workspace.preference =
                self.ui_state.workbench.default_new_session_location;
            self.new_session_draft_initialized = true;
        } else {
            self.close_new_session_rephrase(cx);
        }
        let target = target.or_else(|| {
            initialize_draft
                .then(|| self.inferred_new_session_target())
                .flatten()
        });
        if (initialize_draft || explicit_target)
            && let Some(target) = target
        {
            if explicit_target && self.new_session_plugin_authoring.is_some() {
                self.new_session_plugin_authoring = None;
                self.sync_new_session_input_placeholder(window, cx);
            }
            self.select_new_session_target(target, window, cx);
        }
        self.sync_code_workbench_for_new_session(cx);
        self.new_session_input
            .update(cx, |input, cx| input.focus(window, cx));
        self.sync_composer_command_entry(ComposerTarget::NewSession, cx);
        self.refresh_active_suggestions(ComposerTarget::NewSession, cx);
        // The page can open on an Agent whose download is already running —
        // after a restart, or on a draft the reader came back to — so the wait
        // is picked up here as well as when a catalogue read reports one.
        self.watch_new_session_agent_downloads(cx);
        if primary_tab_changed {
            self.push_current_navigation_entry();
        }
        cx.notify();
    }

    pub(in crate::app) fn clear_submitted_new_session_draft(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_new_session_message_draft(window, cx);
        self.new_session_draft_initialized = false;
        self.new_session_pane_target = None;
        self.new_session_folder_id = None;
        self.new_session_group_id = None;
        self.new_session_workspace.reset_after_success();
    }

    pub(in crate::app) fn clear_new_session_message_draft(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.new_session_attachments.clear();
        self.new_session_command_entry = None;
        self.new_session_schedule = None;
        self.reset_new_session_rephrase();
        self.new_session_input
            .update(cx, |input, cx| input.set_value("", window, cx));
    }

    pub(in crate::app) fn restore_new_session_message_draft(
        &mut self,
        text: String,
        attachments: Vec<InlineComposerAttachment>,
        command_entry: Option<AgentCommandEntry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reset_new_session_rephrase();
        self.new_session_input
            .update(cx, |input, cx| input.set_value(text, window, cx));
        self.new_session_attachments = attachments;
        self.new_session_command_entry = command_entry;
    }

    pub(in crate::app) fn sync_new_session_input_placeholder(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let placeholder: SharedString = if let Some(preview) =
            self.active_prompt_draft_preview(&PromptDraftTarget::NewSession)
            && self.new_session_input.read(cx).value().is_empty()
        {
            SharedString::from(preview.to_string())
        } else if let Some(draft) = self.new_session_plugin_authoring.as_ref() {
            SharedString::from(plugin_authoring_input_placeholder(draft.template))
        } else {
            SharedString::from(
                locale::strings(self.resolved_locale()).new_session_prompt_placeholder,
            )
        };
        self.new_session_input.update(cx, |input, cx| {
            input.set_placeholder(placeholder, window, cx)
        });
    }

    pub(in crate::app) fn open_new_session_for_plugin_authoring(
        &mut self,
        draft: PluginAuthoringDraft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_new_session(None, window, cx);
        self.new_session_plugin_authoring = Some(draft);
        self.new_session_command_entry = None;
        self.new_session_schedule = None;
        self.reset_new_session_rephrase();
        self.sync_new_session_input_placeholder(window, cx);
        self.new_session_input
            .update(cx, |input, cx| input.focus(window, cx));
        self.sync_composer_command_entry(ComposerTarget::NewSession, cx);
        self.refresh_active_suggestions(ComposerTarget::NewSession, cx);
        cx.notify();
    }

    pub(in crate::app) fn exit_new_session_plugin_authoring(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.new_session_plugin_authoring.take().is_some() {
            self.sync_new_session_input_placeholder(window, cx);
            cx.notify();
        }
    }

    pub(in crate::app) fn reopen_plugin_authoring_config(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = self.new_session_plugin_authoring.clone() else {
            return;
        };
        self.open_management(cx);
        self.management_view.update(cx, |management, cx| {
            management.reopen_create_plugin_with_ai(&draft, cx);
        });
    }

    pub(in crate::app) fn open_new_session_with_prompt(
        &mut self,
        workspace_id: Option<vibex_core::WorkspaceId>,
        prompt: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = workspace_id
            .filter(|workspace_id| {
                self.workspaces
                    .iter()
                    .any(|(_, workspace)| workspace.id == *workspace_id)
            })
            .map(NewSessionOpenTarget::Workspace);
        self.open_new_session(target, window, cx);
        self.new_session_attachments.clear();
        self.new_session_command_entry = None;
        self.new_session_schedule = None;
        self.reset_new_session_rephrase();
        self.new_session_input.update(cx, |input, cx| {
            input.set_value(prompt, window, cx);
            let end = input.value().len();
            input.set_selected_range(end..end, cx);
            input.focus(window, cx);
        });
        self.sync_composer_command_entry(ComposerTarget::NewSession, cx);
        self.refresh_active_suggestions(ComposerTarget::NewSession, cx);
        cx.notify();
    }

    pub(in crate::app) fn open_pending_new_session(
        &mut self,
        session: AgentSession,
        selection: SessionRuntimeSelection,
        optimistic_message: Option<OptimisticUserMessage>,
        has_initial_message: bool,
        initial_turn_interrupt: watch::Sender<bool>,
        cx: &mut Context<Self>,
    ) -> u64 {
        let session_id = session.id.clone();
        let project_id = session.project_id.clone();
        self.pending_new_session = Some(PendingNewSession {
            session_id: session_id.clone(),
            previous_session_id: self.selected_session_id.clone(),
        });
        // The authority announces a creation to every client, so the snapshot
        // may already have arrived and registered this session among the
        // delegated rows it cannot place. This is the reply to a creation this
        // client asked for, so the row is a navigation root here whatever the
        // announcement decided first: a registry entry left in place would keep
        // it off the sidebar until the next authoritative list read.
        self.delegated_sessions.remove(session_id.as_str());
        self.upsert_session_snapshot(session);
        // A session created under the shell-wide default starts out already
        // continuing itself. `upsert_session_snapshot` reads the project
        // default, so a session created before its project row exists would
        // otherwise start off and only turn on at the next session-list read.
        if self.auto_continue_enabled_by_default
            && !self
                .auto_continue_disabled_project_ids
                .contains(project_id.as_str())
            && !self
                .ui_state
                .session
                .auto_continue_session_overrides
                .contains_key(session_id.as_str())
        {
            self.auto_continue_session_ids
                .insert(session_id.as_str().to_string());
        }
        self.file_new_session_in_folder(&session_id);
        self.drain_remote_sidebar_mutations(cx);
        self.file_new_session_in_group(&session_id, cx);
        self.place_new_session_in_pane(&session_id);
        self.reconcile_sidebar_state();
        self.publish_sidebar_invalidation();
        self.optimistic_runtime_selections
            .insert(session_id.as_str().to_string(), selection);
        if has_initial_message {
            self.pending_initial_turn_interrupts
                .insert(session_id.as_str().to_string(), initial_turn_interrupt);
            self.set_session_turn_pending(&session_id, true);
            self.begin_session_turn_generation(&session_id);
        }
        let carry_right_rail = self.new_session_open && self.new_session_right_rail_open;
        let carry_right_rail_mode = self.right_rail_mode;
        let carry_plugin = self.plugin_slots.active_right_rail.is_some();
        let carry_preview = self.new_session_open && self.new_session_preview_open;
        self.select_session_with_history(session_id, false, cx);
        if carry_right_rail && !self.right_rail_panel_open() {
            if carry_plugin {
                self.open_right_rail_for_plugin(cx);
            } else {
                let mode = if carry_right_rail_mode == RightRailMode::Git
                    && !self.selected_session_supports_git()
                {
                    RightRailMode::Files
                } else {
                    carry_right_rail_mode
                };
                self.open_right_rail_mode(mode, cx);
            }
        }
        if carry_preview && !self.preview_panel_open() {
            self.show_code_preview_inline(cx);
        }
        if let Some(message) = optimistic_message {
            self.install_optimistic_user_message(message);
        }
        self.agent_loading = false;
        self.session_generation
    }

    pub(in crate::app) fn update_pending_new_session_workspace(
        &mut self,
        workspace: &WorkspaceRecord,
    ) {
        let Some(session_id) = self
            .pending_new_session
            .as_ref()
            .map(|pending| pending.session_id.clone())
        else {
            return;
        };
        let Some(session) = self
            .sessions
            .iter_mut()
            .find(|session| session.id == session_id)
        else {
            return;
        };
        session.project_id = workspace.project_id.clone();
        session.workspace_id = workspace.id.clone();
        session.workspace_root.clone_from(&workspace.root_path);
        session.workspace_mode = workspace.mode;
        session.updated_at_ms = workspace.updated_at_ms;
        self.invalidate_sidebar_projection_cache();
        self.publish_sidebar_invalidation();
    }

    pub(in crate::app) fn fail_pending_new_session(
        &mut self,
        session_id: &VibexSessionId,
        generation: u64,
        draft: SubmittedNewSessionDraft,
        failure: NewSessionFailure,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .pending_new_session
            .as_ref()
            .is_none_or(|pending| pending.session_id != *session_id)
        {
            return;
        }
        let pending = self
            .pending_new_session
            .take()
            .expect("pending new session should still match");
        let active = self.session_generation == generation
            && self.selected_session_id.as_ref() == Some(session_id);

        self.sessions.retain(|session| session.id != *session_id);
        self.pending_remote_new_session_filings
            .retain(|entry| entry.session_id != *session_id);
        self.optimistic_runtime_selections
            .remove(session_id.as_str());
        self.pending_new_session_titles.remove(session_id.as_str());
        let _ = self
            .pending_initial_turn_interrupts
            .remove(session_id.as_str());
        if self
            .pending_initial_turn_interrupt_locks
            .remove(session_id.as_str())
        {
            self.release_initial_turn_interrupt_lock(true);
        }
        self.discard_optimistic_user_messages(session_id);
        // The session never existed, so its durable submission never will
        // either: a locator left behind would poll a key the authority has no
        // record of.
        self.composer_submission_locators
            .retain(|locator| locator.session_id != *session_id);
        let had_queued_messages = self
            .composer_queue
            .iter()
            .any(|message| message.session_id == *session_id);
        if had_queued_messages {
            self.composer_queue
                .retain(|message| message.session_id != *session_id);
            self.composer_queue_changed();
        }
        self.set_session_turn_pending(session_id, false);
        self.forget_session_view(session_id.as_str());
        self.composer_drafts.forget(session_id.as_str());
        self.sync_composer_draft_to_runtime(session_id.as_str(), cx);
        self.reconcile_sidebar_state();

        if active && !self.new_session_open {
            self.new_session_schedule = draft.schedule;
            self.new_session_plugin_authoring = draft.plugin_authoring;
            self.sync_new_session_input_placeholder(window, cx);
            self.restore_new_session_message_draft(
                draft.content.text().to_string(),
                draft.attachments,
                draft.command_entry,
                window,
                cx,
            );
            self.new_session_input
                .update(cx, |input, cx| input.set_value(draft.content, window, cx));
            self.new_session_draft_initialized = true;
            self.new_session_workspace.mark_failed(failure.code);
            self.new_session_error = Some(failure.message);
            if let Some(previous_session_id) =
                pending.previous_session_id.filter(|previous_session_id| {
                    self.sessions
                        .iter()
                        .any(|session| session.id == *previous_session_id)
                })
            {
                self.select_session_with_history(previous_session_id, false, cx);
            } else {
                self.session_generation = self.session_generation.saturating_add(1);
                self.selected_session_id = None;
                self.timeline = TimelineModel::default();
                self.timeline_row_sizes = Rc::new(Vec::new());
                self.invalidate_timeline_render_caches();
                self.runtime_selection = None;
                self.token_usage = None;
                self.agent_loading = false;
                self.agent_turn_pending = false;
                self.queue_agent_ui_state();
            }
            self.new_session_open = true;
            self.reset_new_session_right_panels(cx);
            self.sync_code_workbench_for_new_session(cx);
            self.sync_agent_streaming_surface_visibility();
            self.new_session_input
                .update(cx, |input, cx| input.focus(window, cx));
            self.sync_composer_command_entry(ComposerTarget::NewSession, cx);
            self.refresh_active_suggestions(ComposerTarget::NewSession, cx);
        }
        cx.notify();
    }

    pub(in crate::app) fn current_checkout_for_project(
        &self,
        project_id: &ProjectId,
    ) -> Option<(ProjectRecord, WorkspaceRecord)> {
        self.workspaces
            .iter()
            .find(|(project, workspace)| {
                project.id == *project_id && workspace.mode == WorkspaceMode::CurrentCheckout
            })
            .or_else(|| {
                self.workspaces
                    .iter()
                    .find(|(project, _)| project.id == *project_id)
            })
            .cloned()
    }

    pub(in crate::app) fn inferred_new_session_target(&self) -> Option<NewSessionOpenTarget> {
        self.selected_session()
            .filter(|session| !self.is_bot_session_record(session))
            .map(|session| NewSessionOpenTarget::Project(session.project_id.clone()))
            .or_else(|| {
                let selected_workspace_id =
                    self.ui_state.workbench.selected_workspace_id.as_deref()?;
                self.workspaces
                    .iter()
                    .find(|(_, workspace)| {
                        workspace.id.as_str() == selected_workspace_id
                            && !self.is_bot_home_workspace_record(workspace)
                    })
                    .map(|(project, _)| NewSessionOpenTarget::Project(project.id.clone()))
            })
            .or_else(|| {
                self.workspaces
                    .iter()
                    .find(|(_, workspace)| {
                        workspace.mode == WorkspaceMode::CurrentCheckout
                            && !self.is_bot_home_workspace_record(workspace)
                    })
                    .map(|(project, _)| NewSessionOpenTarget::Project(project.id.clone()))
            })
    }

    pub(in crate::app) fn new_session_managed_root(&self) -> std::path::PathBuf {
        self.config
            .as_ref()
            .map(|config| config.home_dir.clone())
            .unwrap_or_default()
    }

    pub(in crate::app) fn new_session_prompt_title(&self, cx: &App) -> Option<String> {
        let (text, attachments) = self.new_session_draft_payload(cx);
        session_title_from_first_message(&text, &attachments)
    }

    /// The text and attachments a new-session submission would actually carry.
    ///
    /// Attachment metadata outlives a deleted marker so an undo can bring the
    /// overlay back, so emptiness has to be read through the same filter the
    /// submission uses: a marker no longer in the text is not content.
    pub(in crate::app) fn new_session_draft_payload(
        &self,
        cx: &App,
    ) -> (String, Vec<MessageAttachment>) {
        let raw_text = self.new_session_input.read(cx).value().to_string();
        composer_submission_payload(&raw_text, &self.new_session_attachments)
    }

    /// Whether the new-session page holds anything to open a session with.
    ///
    /// A session is created *with* its first message here: the panel's arrow is
    /// the same affordance as the session Composer's send button, which is
    /// disabled on an empty draft. Reading the draft as empty is what keeps a
    /// stray Enter — or a click on that arrow — from creating a session nobody
    /// asked for.
    pub(in crate::app) fn new_session_draft_has_content(&self, cx: &App) -> bool {
        let (text, attachments) = self.new_session_draft_payload(cx);
        !text.trim().is_empty() || !attachments.is_empty()
    }

    pub(in crate::app) fn select_new_session_target(
        &mut self,
        target: NewSessionOpenTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let prompt_title = self.new_session_prompt_title(cx);
        let nonce = RequestId::new().to_string();
        let managed_root = self.new_session_managed_root();
        let ticket = match target {
            NewSessionOpenTarget::Project(project_id) => {
                let Some((project, origin_workspace)) =
                    self.current_checkout_for_project(&project_id)
                else {
                    return;
                };
                let preference = self
                    .ui_state
                    .sidebar
                    .project_location_preferences
                    .get(project.id.as_str())
                    .copied()
                    .unwrap_or(self.ui_state.workbench.default_new_session_location);
                self.new_session_workspace.select_project(
                    &project,
                    &origin_workspace,
                    preference,
                    nonce,
                    managed_root,
                    prompt_title.as_deref(),
                )
            }
            NewSessionOpenTarget::Workspace(workspace_id) => {
                let Some((project, workspace)) = self
                    .workspaces
                    .iter()
                    .find(|(_, workspace)| workspace.id == workspace_id)
                    .cloned()
                else {
                    return;
                };
                let Some((_, origin_workspace)) = self.current_checkout_for_project(&project.id)
                else {
                    return;
                };
                self.new_session_workspace.select_existing_workspace(
                    &project,
                    &origin_workspace,
                    &workspace,
                    nonce,
                    managed_root,
                    prompt_title.as_deref(),
                )
            }
        };
        self.new_session_error = None;
        self.new_session_eligibility_error = None;
        self.sync_new_session_worktree_inputs(window, cx);
        self.probe_new_session_eligibility(ticket, window, cx);
        self.sync_code_workbench_for_new_session(cx);
        self.refresh_active_suggestions(ComposerTarget::NewSession, cx);
        cx.notify();
    }

    /// Aims the new-session page at no project at all.
    ///
    /// The temporary root belongs to the authority that runs the Agent, so the
    /// draft only has to forget the project it was pointed at: the trigger
    /// falls back to the temporary name, the location control disappears with
    /// the Worktree form it carries, and the submission creates the session
    /// against the authority's own root.
    pub(in crate::app) fn choose_temporary_new_session(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.new_session_workspace.clear(
            RequestId::new().to_string(),
            self.new_session_managed_root(),
        );
        self.new_session_workspace.preference =
            self.ui_state.workbench.default_new_session_location;
        // A probe for the project this replaces can still be in flight. Its
        // ticket no longer matches the cleared state, so dropping the task is
        // the whole cleanup.
        self.new_session_eligibility_task = None;
        self.new_session_folder_id = None;
        self.new_session_group_id = None;
        self.new_session_error = None;
        self.new_session_eligibility_error = None;
        self.sync_new_session_worktree_inputs(window, cx);
        self.sync_code_workbench_for_new_session(cx);
        self.refresh_active_suggestions(ComposerTarget::NewSession, cx);
        cx.notify();
    }

    /// Files the draft under `folder_id`, or at the project root for `None`.
    ///
    /// The page's own control is the only writer: it is what the reader changes,
    /// and what a folder row's new-chat action pre-selects. A folder that has
    /// since been deleted, or that no longer belongs to the draft's project, is
    /// ignored rather than written, so a stale id can never file a session
    /// somewhere the sidebar would not show it.
    pub(in crate::app) fn set_new_session_folder(
        &mut self,
        folder_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let next = folder_id.filter(|folder_id| {
            self.ui_state
                .sidebar
                .organization
                .folder(folder_id)
                .is_some_and(|folder| {
                    folder.project_id.is_some()
                        && folder.project_id
                            == self
                                .new_session_workspace
                                .project_id
                                .as_ref()
                                .map(|project_id| project_id.as_str().to_string())
                })
        });
        if self.new_session_folder_id != next {
            self.new_session_folder_id = next;
            cx.notify();
        }
        // A draft is filed under a folder or a group, never both: choosing a
        // folder releases the group the draft may have been aimed at.
        if self.new_session_folder_id.is_some() && self.new_session_group_id.take().is_some() {
            cx.notify();
        }
    }

    /// Aims the draft at `group_id`, or at no group for `None`.
    ///
    /// The page's filing control and a group row's new-chat action are the only
    /// writers. A group that has since been dissolved, or that belongs to
    /// another project or Worktree than the draft runs in, is ignored rather
    /// than written, so a stale id can never promise a membership the sidebar
    /// would not show.
    pub(in crate::app) fn set_new_session_group(
        &mut self,
        group_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let draft_project_id = self
            .new_session_workspace
            .project_id
            .as_ref()
            .map(|project_id| project_id.as_str().to_string());
        let draft_workspace_id = self
            .new_session_workspace
            .fixed_workspace
            .as_ref()
            .map(|workspace| workspace.id.as_str().to_string())
            .or_else(|| {
                self.new_session_workspace
                    .origin_workspace_id
                    .as_ref()
                    .map(|workspace_id| workspace_id.as_str().to_string())
            });
        let next = group_id.filter(|group_id| {
            self.ui_state
                .sidebar
                .organization
                .group(group_id)
                .is_some_and(|group| {
                    Some(group.project_id.clone()) == draft_project_id
                        && draft_workspace_id
                            .as_ref()
                            .is_none_or(|workspace_id| *workspace_id == group.workspace_id)
                })
        });
        if self.new_session_group_id != next {
            self.new_session_group_id = next;
            self.sync_code_workbench_for_new_session(cx);
            cx.notify();
        }
        // A group is single-Worktree, so joining one is a stronger placement
        // than a folder: the folder answer is released with it.
        if self.new_session_group_id.is_some() && self.new_session_folder_id.take().is_some() {
            cx.notify();
        }
    }

    /// The folders and session groups the draft's project offers, in sidebar
    /// order.
    ///
    /// A folder scoped to another Worktree is left out: the sidebar would never
    /// show the session under it, and [`Self::file_new_session_in_folder`] would
    /// decline the placement after the fact. A group is single-Worktree, so it
    /// is offered only for the Worktree the draft runs in. A project with
    /// neither folders nor groups yields an empty list, which is what hides the
    /// control.
    pub(in crate::app) fn new_session_folder_choices(&self) -> Vec<NewSessionFolderChoice> {
        let Some(project_id) = self
            .new_session_workspace
            .project_id
            .as_ref()
            .map(|project_id| project_id.as_str().to_string())
        else {
            return Vec::new();
        };
        let session_workspace_id = self
            .new_session_workspace
            .fixed_workspace
            .as_ref()
            .map(|workspace| workspace.id.as_str().to_string())
            .or_else(|| {
                self.new_session_workspace
                    .origin_workspace_id
                    .as_ref()
                    .map(|workspace_id| workspace_id.as_str().to_string())
            });
        let folders = self
            .ui_state
            .sidebar
            .organization
            .folders_for_project(&project_id);
        // A nested folder's depth is its parent's depth plus one. The walk
        // visits parents first, so one pass over the ordered list is enough.
        let mut depths = BTreeMap::new();
        for (folder_id, _) in &folders {
            let parent = self
                .ui_state
                .sidebar
                .organization
                .parent_of(&SidebarOrganizationItem::Folder(folder_id.clone()));
            let depth = parent
                .as_ref()
                .and_then(|parent| depths.get(parent).copied())
                .map_or(0, |depth| depth + 1);
            depths.insert(folder_id.clone(), depth);
        }
        let mut choices = folders
            .into_iter()
            .filter(|(_, folder)| {
                folder.workspace_id.is_none() || folder.workspace_id == session_workspace_id
            })
            .map(|(folder_id, folder)| NewSessionFolderChoice {
                label: folder.name.clone(),
                depth: depths.get(&folder_id).copied().unwrap_or(0),
                target: NewSessionFilingTarget::Folder(folder_id),
            })
            .collect::<Vec<_>>();
        // A group is a filing answer like a folder, so it is offered in the
        // same control with its own glyph. Groups follow the folders in
        // sidebar order; a group filed inside a folder is indented under it
        // the way a nested folder is.
        let groups = self
            .ui_state
            .sidebar
            .organization
            .groups_for_project(&project_id);
        choices.extend(
            groups
                .into_iter()
                .filter(|(_, group)| {
                    session_workspace_id
                        .as_ref()
                        .is_some_and(|workspace_id| *workspace_id == group.workspace_id)
                })
                .map(|(group_id, group)| {
                    let depth = self
                        .ui_state
                        .sidebar
                        .organization
                        .parent_of(&SidebarOrganizationItem::Group(group_id.clone()))
                        .and_then(|parent| depths.get(&parent).copied())
                        .map_or(0, |depth| depth + 1);
                    NewSessionFolderChoice {
                        label: group.name.clone(),
                        depth,
                        target: NewSessionFilingTarget::Group(group_id),
                    }
                }),
        );
        choices
    }
}
