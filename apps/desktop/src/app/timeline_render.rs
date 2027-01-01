use super::*;

impl VibexWorkbench {
    /// The selection a right-click on `row` should act on, if any.
    pub(in crate::app) fn selection_menu_context_for_row(
        &self,
        window: &mut Window,
        cx: &mut App,
        child_session: Option<&str>,
        prefixes: &[String],
        allow_markdown: bool,
    ) -> Option<SelectionMenuContext> {
        if !TextSelection::has_selection(window, cx)
            || !TextSelection::is_selectable_at(window.mouse_position(), window, cx)
        {
            return None;
        }
        let text = TextSelection::selected_text(window, cx);
        if text.trim().is_empty() || !self.row_has_markdown_selection(child_session, prefixes, cx) {
            return None;
        }
        let markdown = allow_markdown
            .then(|| self.selected_markdown_source(child_session, prefixes, &text, cx))
            .flatten();
        Some(SelectionMenuContext { text, markdown })
    }

    pub(in crate::app) fn build_selection_context_menu(
        &mut self,
        menu: PopupMenu,
        entity: WeakEntity<Self>,
        session_id: Option<VibexSessionId>,
        selection: SelectionMenuContext,
    ) -> PopupMenu {
        let count = selection.text.chars().count();
        let mut menu = menu
            .min_w(px(220.0))
            .max_w(px(320.0))
            .item(PopupMenuItem::label(selection_menu_header(count)))
            .separator();

        let copy_text = selection.text.clone();
        menu = menu.item(
            PopupMenuItem::new(locale::text("Copy", "复制", "複製"))
                .icon(IconName::Copy)
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(copy_text.clone()));
                }),
        );

        if let Some(markdown) = selection.markdown.clone() {
            menu = menu.item(
                PopupMenuItem::new(locale::text(
                    "Copy as Markdown",
                    "复制为 Markdown",
                    "複製為 Markdown",
                ))
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(markdown.clone()));
                }),
            );
        }

        let quote_entity = entity.clone();
        let quote_session_id = session_id;
        let quote_text = selection
            .markdown
            .clone()
            .unwrap_or_else(|| selection.text.clone());
        menu = menu.item(
            PopupMenuItem::new(locale::text(
                "Quote in Composer",
                "引用到输入框",
                "引用到輸入框",
            ))
            .on_click(move |_, window, cx| {
                let text = quote_text.clone();
                let session_id = quote_session_id.clone();
                let _ = quote_entity.update(cx, |this, cx| {
                    this.with_session_view_for_render(session_id.as_ref(), |this| {
                        this.quote_in_composer(&text, window, cx);
                    });
                });
            }),
        );

        let find_entity = entity.clone();
        let find_query = selection_find_query(&selection.text);
        menu = menu.separator().item(
            PopupMenuItem::new(locale::text(
                "Find in Conversation",
                "在会话中查找",
                "在工作階段中尋找",
            ))
            .icon(IconName::Search)
            .disabled(find_query.is_empty())
            .on_click(move |_, window, cx| {
                let query = find_query.clone();
                let _ = find_entity.update(cx, |this, cx| {
                    this.open_conversation_find_with_query(Some(query), window, cx);
                });
            }),
        );

        if let Some(url) = single_external_url(&selection.text) {
            let open_entity = entity.clone();
            menu = menu.item(
                PopupMenuItem::new(locale::text("Open Link", "打开链接", "開啟連結")).on_click(
                    move |_, window, cx| {
                        let _ = open_entity.update(cx, |this, cx| {
                            this.open_web_link(&url, window, cx);
                        });
                    },
                ),
            );
        }

        menu
    }

    pub(in crate::app) fn build_user_message_context_menu(
        &mut self,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut App,
        entity: WeakEntity<Self>,
        context: UserMessageMenuContext,
    ) -> PopupMenu {
        let action_session_id = if context.child_session.is_none() {
            context.session_id.clone()
        } else {
            None
        };
        let prefixes = vec![format!("user-message-text:{}", context.row_id)];
        if let Some(selection) = self.selection_menu_context_for_row(
            window,
            cx,
            context.child_session.as_deref(),
            &prefixes,
            false,
        ) {
            return self.build_selection_context_menu(menu, entity, action_session_id, selection);
        }

        let has_body = !context.row.body.trim().is_empty();
        let has_attachments = context.has_attachments;
        let menu_locator = UserMessageRowAttachmentLocator {
            row_id: context.row.id.clone(),
            item_ids: context.row.item_ids.clone(),
            first_sequence: context.first_sequence,
            last_sequence: context.last_sequence,
            session_id: context.session_id.clone(),
            child_session: context
                .child_session
                .as_deref()
                .and_then(|id| VibexSessionId::parse(id).ok()),
        };
        let timestamp = context.timestamp;
        let locale = self.resolved_locale();
        let mut header = locale::text("You", "你", "你").to_string();
        if let Some(timestamp) = timestamp {
            header.push_str(" · ");
            header.push_str(&format_timeline_hover_time(timestamp, locale));
        }
        if !context.row_is_live_view {
            header.push_str(" · ");
            header.push_str(locale::text("Read only", "只读", "唯讀"));
        }

        let mut menu = menu
            .min_w(px(220.0))
            .max_w(px(320.0))
            .item(PopupMenuItem::label(header))
            .separator();

        if has_body || has_attachments {
            let copy_entity = entity.clone();
            let copy_body = context.row.body.clone();
            let copy_locator = menu_locator.clone();
            let copy_mentions = context.mentions.clone();
            menu = menu.item(
                PopupMenuItem::new(locale::text("Copy", "复制", "複製"))
                    .icon(IconName::Copy)
                    .on_click(move |_, _, cx| {
                        let copy_attachments = copy_entity
                            .upgrade()
                            .map(|entity| {
                                entity
                                    .read(cx)
                                    .resolve_user_message_attachments_for_locator(&copy_locator)
                            })
                            .unwrap_or_default();
                        let copy_item = user_message_clipboard_item_with_mentions(
                            &copy_body,
                            &copy_attachments,
                            &copy_mentions,
                        );
                        cx.write_to_clipboard(copy_item);
                    }),
            );
        }

        if has_body {
            let quote_entity = entity.clone();
            let quote_session_id = action_session_id.clone();
            let quote_text = context.row.body.clone();
            menu = menu.item(
                PopupMenuItem::new(locale::text(
                    "Quote in Composer",
                    "引用到输入框",
                    "引用到輸入框",
                ))
                .on_click(move |_, window, cx| {
                    let text = quote_text.clone();
                    let session_id = quote_session_id.clone();
                    let _ = quote_entity.update(cx, |this, cx| {
                        this.with_session_view_for_render(session_id.as_ref(), |this| {
                            this.quote_in_composer(&text, window, cx);
                        });
                    });
                }),
            );
        }

        if context.foldable {
            let toggle_entity = entity.clone();
            let toggle_session_id = action_session_id.clone();
            let toggle_child_session_id = context
                .child_session
                .as_deref()
                .and_then(|id| VibexSessionId::parse(id).ok());
            let toggle_row_id = context.row.id.clone();
            let toggle_turn_id = context.turn_id.clone();
            let revealed = self.is_user_message_expanded(&context.row.id);
            menu = menu.separator().item(
                PopupMenuItem::new(if revealed {
                    locale::text("Collapse Message", "收起消息", "收合訊息")
                } else {
                    locale::text("Expand Message", "展开消息", "展開訊息")
                })
                .on_click(move |_, _, cx| {
                    let row_id = toggle_row_id.clone();
                    let turn_id = toggle_turn_id.clone();
                    let session_id = toggle_session_id.clone();
                    let child_session_id = toggle_child_session_id.clone();
                    let _ = toggle_entity.update(cx, |this, cx| {
                        this.run_timeline_disclosure_action(
                            session_id.as_ref(),
                            child_session_id.as_ref(),
                            cx,
                            |this, cx| {
                                this.toggle_user_message_expansion(row_id, turn_id, cx);
                            },
                        );
                    });
                }),
            );
        }

        let fork_disabled = self.agent_action_pending
            || self.fork_session_pending
            || self.timeline.needs_authoritative_refetch
            || !context.turn_complete;
        let show_fork =
            context.session_id.is_some() && context.row_is_live_view && context.last_sequence > 0;
        let show_edit = context.latest_user_message
            && context.row_is_live_view
            && context.edit_action_state != UserMessageEditActionState::Hidden;

        if show_fork || show_edit {
            menu = menu.separator();
        }
        if show_fork {
            let fork_entity = entity.clone();
            let fork_session_id = context.session_id.clone();
            let fork_sequence = context.last_sequence;
            menu = menu.item(
                PopupMenuItem::new(locale::text("Fork from Here", "从此处分叉", "從此處分支"))
                    .icon(Icon::default().path("icons/vibex/git-branch.svg"))
                    .disabled(fork_disabled)
                    .on_click(move |_, window, cx| {
                        let Some(session_id) = fork_session_id.clone() else {
                            return;
                        };
                        let _ = fork_entity.update(cx, |this, cx| {
                            this.fork_session_at(session_id, fork_sequence, window, cx);
                        });
                    }),
            );
        }
        if show_edit {
            if show_fork {
                menu = menu.separator();
            }
            let edit_entity = entity.clone();
            let edit_row_id = context.row.id.clone();
            let edit_turn_id = context
                .turn_id
                .clone()
                .unwrap_or_else(|| context.row.id.clone());
            let edit_session_id = context.session_id.clone();
            let edit_user_sequence = context.first_sequence;
            let edit_end_sequence = context.authoritative_end_sequence;
            let edit_body = context.row.body.clone();
            let edit_locator = menu_locator;
            let edit_mentions = context.mentions.clone();
            menu = menu.item(
                PopupMenuItem::new(locale::text(
                    "Edit and Resend",
                    "编辑并重新发送",
                    "編輯並重新傳送",
                ))
                .icon(Icon::default().path("icons/vibex/pencil.svg"))
                .disabled(context.edit_action_state != UserMessageEditActionState::Enabled)
                .on_click(move |_, window, cx| {
                    let Some(source_session_id) = edit_session_id.clone() else {
                        return;
                    };
                    let row_id = edit_row_id.clone();
                    let turn_id = edit_turn_id.clone();
                    let body = edit_body.clone();
                    let locator = edit_locator.clone();
                    let mentions = edit_mentions.clone();
                    let _ = edit_entity.update(cx, |this, cx| {
                        let attachments =
                            this.resolve_user_message_attachments_for_locator(&locator);
                        this.begin_inline_user_message_edit(
                            turn_id,
                            row_id,
                            source_session_id,
                            edit_user_sequence,
                            edit_end_sequence,
                            body,
                            attachments,
                            mentions,
                            window,
                            cx,
                        );
                    });
                }),
            );
        }

        menu
    }

    pub(in crate::app) fn build_agent_message_context_menu(
        &mut self,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut App,
        entity: WeakEntity<Self>,
        context: AgentMessageMenuContext,
    ) -> PopupMenu {
        let action_session_id = if context.child_session.is_none() {
            context.session_id.clone()
        } else {
            None
        };
        let prefixes = vec![
            format!("markdown:{}", context.row_id),
            format!("markdown-chunk:{}", context.row_id),
        ];
        if let Some(selection) = self.selection_menu_context_for_row(
            window,
            cx,
            context.child_session.as_deref(),
            &prefixes,
            true,
        ) {
            return self.build_selection_context_menu(menu, entity, action_session_id, selection);
        }

        let has_body = !context.row.body.trim().is_empty();
        let timestamp = context.timestamp;
        let locale = self.resolved_locale();
        let mut header = locale::text("Agent", "Agent", "Agent").to_string();
        if let Some(timestamp) = timestamp {
            header.push_str(" · ");
            header.push_str(&format_timeline_hover_time(timestamp, locale));
        }
        if context.streaming {
            header.push_str(" · ");
            header.push_str(locale::text("Responding…", "响应中…", "回應中…"));
        }

        let mut menu = menu
            .min_w(px(220.0))
            .max_w(px(320.0))
            .item(PopupMenuItem::label(header))
            .separator();

        if let Some(link_url) = self.markdown_link_at_point_for_row(
            window.mouse_position(),
            context.child_session.as_deref(),
            &prefixes,
            cx,
        ) {
            let is_local = matches!(
                crate::markdown::markdown_link_kind(&link_url),
                crate::markdown::MarkdownLinkKind::Local
            );
            let copy_value = if is_local {
                crate::markdown::normalize_local_file_path(&link_url)
            } else {
                link_url
            };
            if !copy_value.is_empty() {
                let label = if is_local {
                    locale::text("Copy File Path", "复制文件路径", "複製檔案路徑")
                } else {
                    locale::text("Copy Link Address", "复制链接地址", "複製連結位址")
                };
                menu = menu
                    .item(PopupMenuItem::new(label).icon(IconName::Copy).on_click(
                        move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy_value.clone()));
                        },
                    ))
                    .separator();
            }
        }

        if has_body {
            let copy_body = context.row.body.clone();
            menu = menu.item(
                PopupMenuItem::new(if context.streaming {
                    locale::text("Copy Current Text", "复制当前内容", "複製目前內容")
                } else {
                    locale::text("Copy", "复制", "複製")
                })
                .icon(IconName::Copy)
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(copy_body.clone()));
                }),
            );
        }

        if has_body && !context.streaming {
            let plain_body = markdown_plain_text(&context.row.body);
            menu = menu.item(
                PopupMenuItem::new(locale::text(
                    "Copy as Plain Text",
                    "复制为纯文本",
                    "複製為純文字",
                ))
                .on_click(move |_, _, cx| {
                    if !plain_body.trim().is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(plain_body.clone()));
                    }
                }),
            );

            let quote_entity = entity.clone();
            let quote_session_id = action_session_id.clone();
            let quote_text = context.row.body.clone();
            menu = menu.item(
                PopupMenuItem::new(locale::text(
                    "Quote in Composer",
                    "引用到输入框",
                    "引用到輸入框",
                ))
                .on_click(move |_, window, cx| {
                    let text = quote_text.clone();
                    let session_id = quote_session_id.clone();
                    let _ = quote_entity.update(cx, |this, cx| {
                        this.with_session_view_for_render(session_id.as_ref(), |this| {
                            this.quote_in_composer(&text, window, cx);
                        });
                    });
                }),
            );
        }

        if context.foldable && !context.streaming && context.child_session.is_none() {
            let toggle_entity = entity.clone();
            let toggle_session_id = action_session_id.clone();
            let toggle_row_id = context.row.id.clone();
            let toggle_turn_id = context.turn_id.clone();
            let revealed = self.timeline_row_body_revealed(&context.row.id);
            menu = menu.separator().item(
                PopupMenuItem::new(if revealed {
                    locale::text("Collapse Answer", "收起回答", "收合回答")
                } else {
                    locale::text("Expand Answer", "展开回答", "展開回答")
                })
                .on_click(move |_, _, cx| {
                    let row_id = toggle_row_id.clone();
                    let turn_id = toggle_turn_id.clone();
                    let session_id = toggle_session_id.clone();
                    let _ = toggle_entity.update(cx, |this, cx| {
                        this.run_timeline_disclosure_action(
                            session_id.as_ref(),
                            None,
                            cx,
                            |this, cx| {
                                this.toggle_timeline_row_body(row_id, turn_id, cx);
                            },
                        );
                    });
                }),
            );
        }

        let fork_disabled = self.agent_action_pending
            || self.fork_session_pending
            || self.timeline.needs_authoritative_refetch;
        // The child Agent rail is a read-only transcript: forking or stopping
        // from it would act on the focused session instead of the one on screen.
        if !context.streaming
            && context.row_is_live_view
            && context.last_sequence > 0
            && context.child_session.is_none()
        {
            let fork_entity = entity.clone();
            let fork_session_id = context.session_id.clone();
            let fork_sequence = context.last_sequence;
            menu = menu.separator().item(
                PopupMenuItem::new(locale::text("Fork from Here", "从此处分叉", "從此處分支"))
                    .icon(Icon::default().path("icons/vibex/git-branch.svg"))
                    .disabled(fork_disabled)
                    .on_click(move |_, window, cx| {
                        let Some(session_id) = fork_session_id.clone() else {
                            return;
                        };
                        let _ = fork_entity.update(cx, |this, cx| {
                            this.fork_session_at(session_id, fork_sequence, window, cx);
                        });
                    }),
            );
        }

        if context.streaming && context.row_is_live_view && context.child_session.is_none() {
            let stop_entity = entity.clone();
            let stop_session_id = context.session_id.clone();
            menu = menu.separator().item(
                PopupMenuItem::new(locale::text("Stop Response", "停止响应", "停止回應")).on_click(
                    move |_, window, cx| {
                        let _ = stop_entity.update(cx, |this, cx| {
                            // Act on the session whose menu was opened, not on
                            // whichever view the workbench currently borrows.
                            this.with_session_view_for_render(stop_session_id.as_ref(), |this| {
                                this.interrupt_session(window, cx)
                            });
                        });
                    },
                ),
            );
        }

        menu
    }

    pub(in crate::app) fn activity_copy_item(
        entity: WeakEntity<Self>,
        session_id: Option<VibexSessionId>,
        row_id: &str,
        label: &'static str,
        mode: ActivityCopyMode,
    ) -> PopupMenuItem {
        let row_id = row_id.to_string();
        PopupMenuItem::new(label)
            .icon(IconName::Copy)
            .on_click(move |_, _, cx| {
                let row_id = row_id.clone();
                let session_id = session_id.clone();
                let _ = entity.update(cx, |this, cx| {
                    this.with_session_view_for_render(session_id.as_ref(), |this| {
                        this.copy_activity_text(&row_id, mode, cx);
                    });
                });
            })
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn build_activity_context_menu(
        &mut self,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut App,
        entity: WeakEntity<Self>,
        row_id: String,
        session_id: Option<VibexSessionId>,
        row_is_live_view: bool,
    ) -> PopupMenu {
        let Some(row) = self.timeline_row_by_id(&row_id).cloned() else {
            return menu;
        };

        if matches!(
            row.kind,
            TimelineRowKind::Reasoning | TimelineRowKind::Plan | TimelineRowKind::TodoUpdate
        ) {
            let prefixes = vec![
                format!("thought:{}", row.id),
                format!("markdown-chunk:{}", row.id),
            ];
            if let Some(selection) = self.selection_menu_context_for_row(
                window,
                cx,
                self.child_agent_render_session
                    .as_ref()
                    .map(|session_id| session_id.as_str()),
                &prefixes,
                true,
            ) {
                return self.build_selection_context_menu(menu, entity, session_id, selection);
            }
        }

        let payload = self
            .timeline_row_latest_item(&row)
            .map(|item| item.payload.clone());
        let details = self.activity_details(&row);
        let input_label = locale::text("Input", "输入", "輸入");
        let output_label = locale::text("Output", "输出", "輸出");
        let has_input = details.iter().any(|detail| detail.label() == input_label);
        let has_output = details.iter().any(|detail| detail.label() == output_label);
        let has_details = !details.is_empty() || !row.body.trim().is_empty();
        let timestamp = self.timeline_row_timestamp(&row);
        let locale = self.resolved_locale();
        let mut header = activity_row_kind_label(row.kind).to_string();
        if let Some(timestamp) = timestamp {
            header.push_str(" · ");
            header.push_str(&format_timeline_hover_time(timestamp, locale));
        }

        let mut menu = menu
            .min_w(px(220.0))
            .max_w(px(320.0))
            .item(PopupMenuItem::label(header))
            .separator();

        match row.kind {
            TimelineRowKind::Reasoning => {
                let open = self.reasoning_row_open(&row.id);
                let toggle_entity = entity.clone();
                let toggle_session_id = session_id.clone();
                let toggle_row_id = row.id.clone();
                let toggle_turn_id = row.turn_id.clone();
                menu = menu
                    .item(Self::activity_copy_item(
                        entity.clone(),
                        session_id.clone(),
                        &row.id,
                        locale::text("Copy Thought", "复制思考", "複製思考"),
                        ActivityCopyMode::Primary,
                    ))
                    .when(row_is_live_view && !row.body.trim().is_empty(), |menu| {
                        let quote_entity = entity.clone();
                        let quote_session_id = session_id.clone();
                        let quote_row_id = row.id.clone();
                        menu.item(
                            PopupMenuItem::new(locale::text(
                                "Quote in Composer",
                                "引用到输入框",
                                "引用到輸入框",
                            ))
                            .on_click(move |_, window, cx| {
                                let row_id = quote_row_id.clone();
                                let session_id = quote_session_id.clone();
                                let _ = quote_entity.update(cx, |this, cx| {
                                    this.with_session_view_for_render(
                                        session_id.as_ref(),
                                        |this| {
                                            let body = this
                                                .timeline_row_by_id(&row_id)
                                                .map(|row| row.body.clone())
                                                .unwrap_or_default();
                                            this.quote_in_composer(&body, window, cx);
                                        },
                                    );
                                });
                            }),
                        )
                    })
                    .separator()
                    .item(
                        PopupMenuItem::new(if open {
                            locale::text("Collapse Thought", "收起思考", "收合思考")
                        } else {
                            locale::text("Expand Thought", "展开思考", "展開思考")
                        })
                        .on_click(move |_, _, cx| {
                            let row_id = toggle_row_id.clone();
                            let turn_id = toggle_turn_id.clone();
                            let session_id = toggle_session_id.clone();
                            let _ = toggle_entity.update(cx, |this, cx| {
                                this.run_timeline_disclosure_action(
                                    session_id.as_ref(),
                                    None,
                                    cx,
                                    |this, cx| {
                                        this.toggle_reasoning_expansion(row_id, turn_id, open, cx);
                                    },
                                );
                            });
                        }),
                    );
            }
            TimelineRowKind::Plan | TimelineRowKind::TodoUpdate => {
                let open = self
                    .timeline_command_expansion
                    .get(&row.id)
                    .copied()
                    .unwrap_or(false);
                let toggle_entity = entity.clone();
                let toggle_session_id = session_id.clone();
                let toggle_row_id = row.id.clone();
                let toggle_turn_id = row.turn_id.clone();
                menu = menu
                    .item(Self::activity_copy_item(
                        entity.clone(),
                        session_id.clone(),
                        &row.id,
                        locale::text("Copy Plan", "复制计划", "複製計畫"),
                        ActivityCopyMode::Primary,
                    ))
                    .when(row_is_live_view && !row.body.trim().is_empty(), |menu| {
                        let quote_entity = entity.clone();
                        let quote_session_id = session_id.clone();
                        let quote_row_id = row.id.clone();
                        menu.item(
                            PopupMenuItem::new(locale::text(
                                "Quote in Composer",
                                "引用到输入框",
                                "引用到輸入框",
                            ))
                            .on_click(move |_, window, cx| {
                                let row_id = quote_row_id.clone();
                                let session_id = quote_session_id.clone();
                                let _ = quote_entity.update(cx, |this, cx| {
                                    this.with_session_view_for_render(
                                        session_id.as_ref(),
                                        |this| {
                                            let body = this
                                                .timeline_row_by_id(&row_id)
                                                .map(|row| row.body.clone())
                                                .unwrap_or_default();
                                            this.quote_in_composer(&body, window, cx);
                                        },
                                    );
                                });
                            }),
                        )
                    })
                    .separator()
                    .item(
                        PopupMenuItem::new(if open {
                            locale::text("Collapse Plan", "收起计划", "收合計畫")
                        } else {
                            locale::text("Expand Plan", "展开计划", "展開計畫")
                        })
                        .on_click(move |_, _, cx| {
                            let row_id = toggle_row_id.clone();
                            let turn_id = toggle_turn_id.clone();
                            let session_id = toggle_session_id.clone();
                            let _ = toggle_entity.update(cx, |this, cx| {
                                this.run_timeline_disclosure_action(
                                    session_id.as_ref(),
                                    None,
                                    cx,
                                    |this, _| {
                                        this.set_timeline_disclosure(
                                            row_id,
                                            turn_id.as_deref(),
                                            !open,
                                        );
                                    },
                                );
                            });
                        }),
                    );
            }
            TimelineRowKind::Command => {
                let open = self
                    .timeline_command_expansion
                    .get(&row.id)
                    .copied()
                    .unwrap_or(false);
                let toggle_entity = entity.clone();
                let toggle_session_id = session_id.clone();
                let toggle_row_id = row.id.clone();
                let toggle_turn_id = row.turn_id.clone();
                menu = menu
                    .item(Self::activity_copy_item(
                        entity.clone(),
                        session_id.clone(),
                        &row.id,
                        locale::text("Copy Command", "复制命令", "複製命令"),
                        ActivityCopyMode::Primary,
                    ))
                    .when(has_output, |menu| {
                        menu.item(Self::activity_copy_item(
                            entity.clone(),
                            session_id.clone(),
                            &row.id,
                            locale::text("Copy Output", "复制输出", "複製輸出"),
                            ActivityCopyMode::Output,
                        ))
                    })
                    .item(Self::activity_copy_item(
                        entity.clone(),
                        session_id.clone(),
                        &row.id,
                        locale::text("Copy Details", "复制详情", "複製詳細資料"),
                        ActivityCopyMode::Details,
                    ))
                    .separator()
                    .item(
                        PopupMenuItem::new(if open {
                            locale::text("Hide Details", "隐藏详情", "隱藏詳細資料")
                        } else {
                            locale::text("Show Details", "显示详情", "顯示詳細資料")
                        })
                        .on_click(move |_, _, cx| {
                            let row_id = toggle_row_id.clone();
                            let turn_id = toggle_turn_id.clone();
                            let session_id = toggle_session_id.clone();
                            let _ = toggle_entity.update(cx, |this, cx| {
                                this.run_timeline_disclosure_action(
                                    session_id.as_ref(),
                                    None,
                                    cx,
                                    |this, _| {
                                        this.set_timeline_disclosure(
                                            row_id,
                                            turn_id.as_deref(),
                                            !open,
                                        );
                                    },
                                );
                            });
                        }),
                    );
            }
            TimelineRowKind::FileOperation => {
                let viewed_image_activity = timeline_activity::project(&row, payload.as_ref());
                let viewed_image_path =
                    self.timeline_viewed_image_path(&row, &viewed_image_activity);
                let is_viewed_image = viewed_image_path.is_some();
                let open = self
                    .timeline_command_expansion
                    .get(&row.id)
                    .copied()
                    .unwrap_or(is_viewed_image);
                let file_path = payload.as_ref().and_then(|payload| match payload {
                    TimelinePayload::FileOperation(operation) => Some(operation.path.clone()),
                    _ => None,
                });
                let workspace_root = self
                    .view_session()
                    .map(|session| session.workspace_root.clone())
                    .unwrap_or_default();
                let open_path = file_path.as_deref().and_then(|path| {
                    agent_file_operation_preview_path(path, Some(workspace_root.as_str()))
                });
                let has_diff = payload.as_ref().is_some_and(|payload| {
                    matches!(
                        payload,
                        TimelinePayload::FileOperation(operation)
                            if operation.canonical_patch().is_some()
                    )
                });
                let preview_label = viewed_image_activity.target().to_string();
                let preview_entity = entity.clone();
                let toggle_entity = entity.clone();
                let toggle_session_id = session_id.clone();
                let toggle_row_id = row.id.clone();
                let toggle_turn_id = row.turn_id.clone();
                let open_entity = entity.clone();
                let reveal_entity = entity.clone();
                let reveal_path = open_path.clone();
                menu = menu
                    .when_some(viewed_image_path, |menu, image_path| {
                        let label = if preview_label.trim().is_empty() {
                            image_path
                                .file_name()
                                .map(|name| name.to_string_lossy().into_owned())
                                .unwrap_or_else(|| image_path.display().to_string())
                        } else {
                            preview_label.clone()
                        };
                        menu.item(
                            PopupMenuItem::new(locale::text(
                                "Preview image",
                                "预览图片",
                                "預覽圖片",
                            ))
                            .icon(IconName::Eye)
                            .on_click(move |_, window, cx| {
                                let path = image_path.clone();
                                let label = label.clone();
                                let _ = preview_entity.update(cx, |this, cx| {
                                    this.open_session_image_preview(path, label, window, cx);
                                });
                            }),
                        )
                    })
                    .when_some(open_path.filter(|_| !is_viewed_image), |menu, path| {
                        let open_path = path.clone();
                        menu.item(
                            PopupMenuItem::new(locale::text(
                                "Open in Editor",
                                "在编辑器中打开",
                                "在編輯器中開啟",
                            ))
                            .icon(IconName::FolderOpen)
                            .on_click(move |_, window, cx| {
                                let path = open_path.clone();
                                let _ = open_entity.update(cx, |this, cx| {
                                    this.open_code_file(path, window, cx);
                                });
                            }),
                        )
                    })
                    .when_some(reveal_path, |menu, path| {
                        let reveal_path = path.clone();
                        menu.item(
                            PopupMenuItem::new(locale::text(
                                "Reveal in Files",
                                "在文件树中显示",
                                "在檔案樹中顯示",
                            ))
                            .on_click(move |_, window, cx| {
                                let path = reveal_path.clone();
                                let _ = reveal_entity.update(cx, |this, cx| {
                                    this.reveal_session_image_in_files(&path, window, cx);
                                });
                            }),
                        )
                    })
                    .item(Self::activity_copy_item(
                        entity.clone(),
                        session_id.clone(),
                        &row.id,
                        locale::text("Copy Path", "复制路径", "複製路徑"),
                        ActivityCopyMode::Path,
                    ))
                    .when(has_diff, |menu| {
                        menu.item(Self::activity_copy_item(
                            entity.clone(),
                            session_id.clone(),
                            &row.id,
                            locale::text("Copy Diff", "复制差异", "複製差異"),
                            ActivityCopyMode::Diff,
                        ))
                    })
                    .when(has_details || is_viewed_image, |menu| {
                        let toggle_label = match (is_viewed_image, open) {
                            (true, true) => locale::text("Hide Image", "隐藏图片", "隱藏圖片"),
                            (true, false) => locale::text("Show Image", "显示图片", "顯示圖片"),
                            (false, true) => {
                                locale::text("Hide Details", "隐藏详情", "隱藏詳細資料")
                            }
                            (false, false) => {
                                locale::text("Show Details", "显示详情", "顯示詳細資料")
                            }
                        };
                        menu.separator()
                            .item(PopupMenuItem::new(toggle_label).on_click({
                                let toggle_entity = toggle_entity.clone();
                                let toggle_session_id = toggle_session_id.clone();
                                let row_id = toggle_row_id.clone();
                                let turn_id = toggle_turn_id.clone();
                                move |_, _, cx| {
                                    let row_id = row_id.clone();
                                    let turn_id = turn_id.clone();
                                    let session_id = toggle_session_id.clone();
                                    let _ = toggle_entity.update(cx, |this, cx| {
                                        this.run_timeline_disclosure_action(
                                            session_id.as_ref(),
                                            None,
                                            cx,
                                            |this, _| {
                                                this.set_timeline_disclosure(
                                                    row_id,
                                                    turn_id.as_deref(),
                                                    !open,
                                                );
                                            },
                                        );
                                    });
                                }
                            }))
                    });
            }
            TimelineRowKind::ToolCall
            | TimelineRowKind::WebSearch
            | TimelineRowKind::Collaboration => {
                let viewed_image_activity = (row.kind == TimelineRowKind::ToolCall)
                    .then(|| timeline_activity::project(&row, payload.as_ref()));
                let viewed_image_path = viewed_image_activity
                    .as_ref()
                    .and_then(|activity| self.timeline_viewed_image_path(&row, activity));
                if let Some(image_path) = viewed_image_path {
                    let open = self
                        .timeline_command_expansion
                        .get(&row.id)
                        .copied()
                        .unwrap_or(true);
                    let workspace_root = self
                        .view_session()
                        .map(|session| session.workspace_root.clone())
                        .unwrap_or_default();
                    let reveal_path = agent_file_operation_preview_path(
                        &image_path.to_string_lossy(),
                        Some(workspace_root.as_str()),
                    );
                    let preview_label = viewed_image_activity
                        .as_ref()
                        .map(|activity| activity.target().trim().to_string())
                        .filter(|label| !label.is_empty())
                        .unwrap_or_else(|| {
                            image_path
                                .file_name()
                                .map(|name| name.to_string_lossy().into_owned())
                                .unwrap_or_else(|| image_path.display().to_string())
                        });
                    let copy_path = image_path.to_string_lossy().into_owned();
                    let preview_entity = entity.clone();
                    let reveal_entity = entity.clone();
                    let toggle_entity = entity.clone();
                    let toggle_session_id = session_id.clone();
                    let toggle_row_id = row.id.clone();
                    let toggle_turn_id = row.turn_id.clone();
                    menu = menu
                        .item(
                            PopupMenuItem::new(locale::text(
                                "Preview image",
                                "预览图片",
                                "預覽圖片",
                            ))
                            .icon(IconName::Eye)
                            .on_click(move |_, window, cx| {
                                let path = image_path.clone();
                                let label = preview_label.clone();
                                let _ = preview_entity.update(cx, |this, cx| {
                                    this.open_session_image_preview(path, label, window, cx);
                                });
                            }),
                        )
                        .when_some(reveal_path, |menu, path| {
                            let reveal_path = path.clone();
                            menu.item(
                                PopupMenuItem::new(locale::text(
                                    "Reveal in Files",
                                    "在文件树中显示",
                                    "在檔案樹中顯示",
                                ))
                                .on_click(move |_, window, cx| {
                                    let path = reveal_path.clone();
                                    let _ = reveal_entity.update(cx, |this, cx| {
                                        this.reveal_session_image_in_files(&path, window, cx);
                                    });
                                }),
                            )
                        })
                        .item(
                            PopupMenuItem::new(locale::text("Copy Path", "复制路径", "複製路徑"))
                                .icon(IconName::Copy)
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        copy_path.clone(),
                                    ));
                                }),
                        )
                        .separator()
                        .item(
                            PopupMenuItem::new(if open {
                                locale::text("Hide Image", "隐藏图片", "隱藏圖片")
                            } else {
                                locale::text("Show Image", "显示图片", "顯示圖片")
                            })
                            .on_click(move |_, _, cx| {
                                let row_id = toggle_row_id.clone();
                                let turn_id = toggle_turn_id.clone();
                                let session_id = toggle_session_id.clone();
                                let _ = toggle_entity.update(cx, |this, cx| {
                                    this.run_timeline_disclosure_action(
                                        session_id.as_ref(),
                                        None,
                                        cx,
                                        |this, _| {
                                            this.set_timeline_disclosure(
                                                row_id,
                                                turn_id.as_deref(),
                                                !open,
                                            );
                                        },
                                    );
                                });
                            }),
                        );
                } else {
                    let open = self
                        .timeline_command_expansion
                        .get(&row.id)
                        .copied()
                        .unwrap_or(false);
                    let toggle_entity = entity.clone();
                    let toggle_session_id = session_id.clone();
                    let toggle_row_id = row.id.clone();
                    let toggle_turn_id = row.turn_id.clone();
                    menu = menu
                        .when(has_input, |menu| {
                            menu.item(Self::activity_copy_item(
                                entity.clone(),
                                session_id.clone(),
                                &row.id,
                                locale::text("Copy Input", "复制输入", "複製輸入"),
                                ActivityCopyMode::Input,
                            ))
                        })
                        .when(has_output, |menu| {
                            menu.item(Self::activity_copy_item(
                                entity.clone(),
                                session_id.clone(),
                                &row.id,
                                locale::text("Copy Output", "复制输出", "複製輸出"),
                                ActivityCopyMode::Output,
                            ))
                        })
                        .item(Self::activity_copy_item(
                            entity.clone(),
                            session_id.clone(),
                            &row.id,
                            locale::text("Copy Details", "复制详情", "複製詳細資料"),
                            ActivityCopyMode::Details,
                        ))
                        .separator()
                        .item(
                            PopupMenuItem::new(if open {
                                locale::text("Hide Details", "隐藏详情", "隱藏詳細資料")
                            } else {
                                locale::text("Show Details", "显示详情", "顯示詳細資料")
                            })
                            .on_click(move |_, _, cx| {
                                let row_id = toggle_row_id.clone();
                                let turn_id = toggle_turn_id.clone();
                                let session_id = toggle_session_id.clone();
                                let _ = toggle_entity.update(cx, |this, cx| {
                                    this.run_timeline_disclosure_action(
                                        session_id.as_ref(),
                                        None,
                                        cx,
                                        |this, _| {
                                            this.set_timeline_disclosure(
                                                row_id,
                                                turn_id.as_deref(),
                                                !open,
                                            );
                                        },
                                    );
                                });
                            }),
                        );
                }
            }
            TimelineRowKind::Error => {
                menu = menu
                    .item(Self::activity_copy_item(
                        entity.clone(),
                        session_id.clone(),
                        &row.id,
                        locale::text("Copy Error", "复制错误", "複製錯誤"),
                        ActivityCopyMode::Primary,
                    ))
                    .when(row_is_live_view && !row.body.trim().is_empty(), |menu| {
                        let quote_entity = entity.clone();
                        let quote_session_id = session_id.clone();
                        let quote_row_id = row.id.clone();
                        menu.item(
                            PopupMenuItem::new(locale::text(
                                "Quote in Composer",
                                "引用到输入框",
                                "引用到輸入框",
                            ))
                            .on_click(move |_, window, cx| {
                                let row_id = quote_row_id.clone();
                                let session_id = quote_session_id.clone();
                                let _ = quote_entity.update(cx, |this, cx| {
                                    this.with_session_view_for_render(
                                        session_id.as_ref(),
                                        |this| {
                                            let body = this
                                                .timeline_row_by_id(&row_id)
                                                .map(|row| row.body.clone())
                                                .unwrap_or_default();
                                            this.quote_in_composer(&body, window, cx);
                                        },
                                    );
                                });
                            }),
                        )
                    });
            }
            TimelineRowKind::PermissionRequest => {
                let request = self.permission_request_for_row(&row);
                let pending = request
                    .as_ref()
                    .is_some_and(|request| permission_request_is_pending(&row, request));
                let review_entity = entity.clone();
                let review_session_id = session_id.clone();
                let copy_entity = entity.clone();
                let copy_session_id = session_id.clone();
                let copy_row_id = row.id.clone();
                menu = menu
                    .when(pending, |menu| {
                        menu.item(
                            PopupMenuItem::new(locale::text(
                                "Review Request",
                                "查看请求",
                                "查看請求",
                            ))
                            .icon(IconName::Eye)
                            .on_click(move |_, _, cx| {
                                let session_id = review_session_id.clone();
                                let _ = review_entity.update(cx, |this, cx| {
                                    this.with_session_view_for_render(
                                        session_id.as_ref(),
                                        |this| {
                                            this.reveal_pending_permission_card(cx);
                                        },
                                    );
                                });
                            }),
                        )
                    })
                    .item(
                        PopupMenuItem::new(locale::text(
                            "Copy Request",
                            "复制请求内容",
                            "複製請求內容",
                        ))
                        .icon(IconName::Copy)
                        .on_click(move |_, _, cx| {
                            let row_id = copy_row_id.clone();
                            let session_id = copy_session_id.clone();
                            let _ = copy_entity.update(cx, |this, cx| {
                                this.with_session_view_for_render(session_id.as_ref(), |this| {
                                    this.copy_permission_request_text(&row_id, cx);
                                });
                            });
                        }),
                    );
            }
            _ => {
                menu = menu.item(Self::activity_copy_item(
                    entity.clone(),
                    session_id,
                    &row.id,
                    locale::text("Copy", "复制", "複製"),
                    ActivityCopyMode::Primary,
                ));
            }
        }

        menu
    }

    pub(in crate::app) fn build_turn_context_menu(
        &self,
        menu: PopupMenu,
        entity: WeakEntity<Self>,
        context: TurnMenuContext,
    ) -> PopupMenu {
        let mut menu = menu
            .min_w(px(220.0))
            .max_w(px(320.0))
            .item(PopupMenuItem::label(
                locale::text("This Turn", "本轮", "本輪").to_string(),
            ))
            .separator();

        if context.process_collapsible {
            let toggle_entity = entity.clone();
            let toggle_session_id = context.session_id.clone();
            let turn_id = context.turn_id.clone();
            let expanded = context.process_expanded;
            menu = menu.item(
                PopupMenuItem::new(if expanded {
                    locale::text("Collapse Process", "收起过程", "收合過程")
                } else {
                    locale::text("Expand Process", "展开过程", "展開過程")
                })
                .on_click(move |_, _, cx| {
                    let turn_id = turn_id.clone();
                    let session_id = toggle_session_id.clone();
                    let _ = toggle_entity.update(cx, |this, cx| {
                        this.run_timeline_disclosure_action(
                            session_id.as_ref(),
                            None,
                            cx,
                            |this, _| {
                                this.prepare_timeline_disclosure(Some(&turn_id), !expanded);
                                this.timeline_process_expansion.insert(turn_id, !expanded);
                            },
                        );
                    });
                }),
            );
        }

        let copy_entity = entity.clone();
        let copy_session_id = context.session_id.clone();
        let copy_turn_id = context.turn_id.clone();
        menu = menu.item(
            PopupMenuItem::new(locale::text("Copy Turn", "复制本轮", "複製本輪"))
                .icon(IconName::Copy)
                .on_click(move |_, _, cx| {
                    let turn_id = copy_turn_id.clone();
                    let session_id = copy_session_id.clone();
                    let _ = copy_entity.update(cx, |this, cx| {
                        this.with_session_view_for_render(session_id.as_ref(), |this| {
                            this.copy_turn(&turn_id, cx);
                        });
                    });
                }),
        );

        let helper_ai_enabled =
            self.helper_ai_supported() && self.helper_ai_preferences().is_configured();
        let turn_translated = context.session_id.as_ref().is_some_and(|sid| {
            self.translation_state
                .turn_has_translation(sid.as_str(), &context.turn_id)
        });
        let translate_entity = entity.clone();
        let translate_session_id = context.session_id.clone();
        let translate_turn_id = context.turn_id.clone();
        menu = menu.item(
            PopupMenuItem::new(locale::text("Translate Turn", "翻译本轮", "翻譯本輪"))
                .icon(Icon::default().path("icons/vibex/globe.svg"))
                .disabled(!helper_ai_enabled)
                .on_click(move |_, window, cx| {
                    let turn_id = translate_turn_id.clone();
                    let sid = translate_session_id.clone();
                    let _ = translate_entity.update(cx, |this, cx| {
                        this.start_turn_translation(sid, turn_id, window, cx);
                    });
                }),
        );
        if turn_translated {
            let hide_entity = entity.clone();
            let hide_session_id = context.session_id.clone();
            let hide_turn_id = context.turn_id.clone();
            menu = menu.item(
                PopupMenuItem::new(locale::text("Hide Translation", "隐藏译文", "隱藏譯文"))
                    .on_click(move |_, _, cx| {
                        let turn_id = hide_turn_id.clone();
                        let sid = hide_session_id.clone();
                        let _ = hide_entity.update(cx, |this, cx| {
                            if let Some(sid) = sid.as_ref() {
                                this.translation_state
                                    .clear_turn_translations(sid.as_str(), &turn_id);
                                this.notify_timeline_surface_views_only(cx);
                                cx.notify();
                            }
                        });
                    }),
            );
        }

        if context.row_is_live_view && context.fork_sequence > 0 {
            let fork_entity = entity.clone();
            let fork_session_id = context.session_id.clone();
            let fork_sequence = context.fork_sequence;
            menu = menu.separator().item(
                PopupMenuItem::new(locale::text("Fork from Here", "从此处分叉", "從此處分支"))
                    .icon(Icon::default().path("icons/vibex/git-branch.svg"))
                    .disabled(context.fork_disabled)
                    .on_click(move |_, window, cx| {
                        let Some(session_id) = fork_session_id.clone() else {
                            return;
                        };
                        let _ = fork_entity.update(cx, |this, cx| {
                            this.fork_session_at(session_id, fork_sequence, window, cx);
                        });
                    }),
            );
        }

        menu
    }

    pub(in crate::app) fn build_timeline_context_menu(
        &self,
        menu: PopupMenu,
        entity: WeakEntity<Self>,
    ) -> PopupMenu {
        let has_conversation = !self.conversation_turns_cache.is_empty();
        let mut menu = menu
            .min_w(px(220.0))
            .max_w(px(320.0))
            .item(PopupMenuItem::label(
                locale::text("Conversation", "会话", "工作階段").to_string(),
            ))
            .separator();

        if has_conversation {
            let copy_entity = entity.clone();
            menu = menu.item(
                PopupMenuItem::new(locale::text(
                    "Copy Conversation",
                    "复制会话",
                    "複製工作階段",
                ))
                .icon(IconName::Copy)
                .on_click(move |_, _, cx| {
                    let _ = copy_entity.update(cx, |this, cx| this.copy_conversation(cx));
                }),
            );
        }

        let find_entity = entity.clone();
        menu = menu.item(
            PopupMenuItem::new(locale::text(
                "Find in Conversation",
                "在会话中查找",
                "在工作階段中尋找",
            ))
            .icon(IconName::Search)
            .disabled(!has_conversation)
            .on_click(move |_, window, cx| {
                let _ = find_entity.update(cx, |this, cx| {
                    this.open_conversation_find_with_query(None, window, cx)
                });
            }),
        );

        if !self.timeline_follow.following_bottom {
            let jump_entity = entity.clone();
            menu = menu.item(
                PopupMenuItem::new(locale::text("Jump to Latest", "跳到最新", "跳至最新"))
                    .on_click(move |_, _, cx| {
                        let _ = jump_entity.update(cx, |this, cx| {
                            this.timeline_scroll_wheel_idle_task = None;
                            this.timeline_follow.set_following_bottom(true);
                            this.request_timeline_scroll_to_latest();
                            cx.notify();
                        });
                    }),
            );
        }

        menu
    }

    pub(in crate::app) fn copy_permission_request_text(
        &self,
        row_id: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.timeline_row_by_id(row_id) else {
            return;
        };
        let Some(request) = self.permission_request_for_row(row) else {
            return;
        };
        let mut text = request.title;
        for detail in request.details {
            text.push('\n');
            text.push_str(&detail.label);
            text.push_str(": ");
            text.push_str(&detail.value);
        }
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }

    /// Whether the turn a row belongs to is still producing output.
    ///
    /// The row's own `streaming` flag says what the projection saw last, which
    /// outlives the turn when an answer arrived as deltas and never as a final
    /// message. Liveness belongs to the turn, so it is read from the turn.
    pub(in crate::app) fn row_turn_is_live(&self, row: &TimelineRow) -> bool {
        row.turn_id
            .as_deref()
            .and_then(|turn_id| self.timeline_turn_by_id(turn_id))
            .is_some_and(|turn| self.activity_turn_is_live(&turn))
    }

    /// Whether a row is still producing output.
    ///
    /// The projection's `streaming` flag is what it saw last, and it outlives
    /// the turn whenever an answer arrived as deltas and never as a final
    /// message. Everything that means "still arriving" — the fold, the unit
    /// window's measured-height hold, the spinner — reads it through the turn,
    /// because a finished row that still claims to be arriving is re-measured
    /// on every frame it is in the view.
    pub(in crate::app) fn row_is_arriving(&self, row: &TimelineRow) -> bool {
        row.streaming && self.row_turn_is_live(row)
    }

    /// Whether a prose row is still producing output.
    pub(in crate::app) fn prose_row_is_arriving(&self, row: &TimelineRow) -> bool {
        self.row_is_arriving(row)
            && matches!(
                row.kind,
                TimelineRowKind::AgentMessage | TimelineRowKind::Reasoning
            )
    }

    /// Whether a row's body is drawn folded, with its turn's liveness resolved.
    pub(in crate::app) fn row_body_folds(&self, row: &TimelineRow) -> bool {
        timeline_row_body_folds(row, self.row_turn_is_live(row))
    }

    /// Keep the answer of a turn that just finished on screen open.
    ///
    /// A turn that lands while its session is the one on screen is a turn the
    /// reader is watching. Folding its answer at that instant hands them a
    /// control to press before they can read what just arrived, so the answer is
    /// left whole — with the control that folds it, for when they are done with
    /// it. A turn that settles out of sight folds on its own, as before.
    pub(in crate::app) fn keep_watched_turn_answer_open(&mut self) {
        let rows = {
            let turns = self.conversation_turns_cached();
            let Some(turn) = turns.last() else {
                return;
            };
            turn.conclusion_row
                .iter()
                .chain(turn.process_rows.iter())
                .filter(|row| {
                    matches!(row.kind, TimelineRowKind::AgentMessage)
                        && row.body.len() > TIMELINE_BODY_VISIBLE_BYTES
                })
                .map(|row| row.id.clone())
                .collect::<Vec<_>>()
        };
        for row in rows {
            self.timeline_body.reveal.insert(row, true);
        }
    }

    /// Whether the reader asked for a row's whole body.
    pub(in crate::app) fn timeline_row_body_revealed(&self, row_id: &str) -> bool {
        self.timeline_body
            .reveal
            .get(row_id)
            .copied()
            .unwrap_or(false)
    }

    /// Whether a reasoning row's whole body is drawn.
    ///
    /// Opening the row by hand is that request — the click is the reader saying
    /// they want to read the thought. A row the *preference* opened is still
    /// folded: the preference asks for thoughts to be readable, not for every
    /// thought to be laid out in full on every frame.
    pub(in crate::app) fn reasoning_body_revealed(&self, row: &TimelineRow) -> bool {
        self.timeline_row_body_revealed(&row.id)
            || self
                .reasoning_expansion
                .get(&row.id)
                .copied()
                .unwrap_or(false)
    }

    /// The body a settled row's surface draws, and the bytes the fold hides.
    ///
    /// The estimator's answer, uncached: a turn's sizes are rebuilt when its
    /// shape changes rather than every frame, so this scan is not on the frame
    /// path. The render path takes the same cut through
    /// [`Self::timeline_row_body_source`], keyed by the row's revision.
    pub(in crate::app) fn visible_row_body<'a>(&self, row: &'a TimelineRow) -> (&'a str, usize) {
        if !self.row_body_folds(row) || self.timeline_row_body_revealed(&row.id) {
            return (row.body.as_str(), 0);
        }
        folded_body_parts(row.body.as_str())
    }

    /// The reasoning body a row draws after its first line, and what the fold hides.
    pub(in crate::app) fn visible_reasoning_body<'a>(
        &self,
        row: &TimelineRow,
        remaining: Option<&'a str>,
    ) -> (Option<&'a str>, usize) {
        let Some(source) = remaining else {
            return (None, 0);
        };
        if !self.row_body_folds(row) || self.reasoning_body_revealed(row) {
            return (Some(source), 0);
        }
        let (head, hidden) = folded_body_parts(source);
        (Some(head), hidden)
    }

    /// Where a body is cut for the folded shape, cached by the row's revision.
    ///
    /// The same cut serves the row's surface and its measurement, and a reader
    /// who opens the whole body gets its whole length under the same key — the
    /// revision is the row's, so a growing body re-cuts itself.
    pub(in crate::app) fn timeline_body_fold_cut(
        &mut self,
        row_id: &str,
        revision: i64,
        body: &str,
        revealed: bool,
    ) -> usize {
        if let Some((cached_revision, fold)) = self.timeline_body.folds.get(row_id)
            && *cached_revision == revision
            && fold.revealed == revealed
        {
            return fold.cut.min(body.len());
        }
        let cut = folded_body_parts(body).0.len();
        insert_bounded_timeline_projection(
            &mut self.timeline_body.folds,
            row_id.to_string(),
            revision,
            TimelineBodyFold { revealed, cut },
            TIMELINE_BODY_FOLD_CACHE_LIMIT,
            TIMELINE_BODY_FOLD_CACHE_BYTES,
            |_| std::mem::size_of::<TimelineBodyFold>(),
        );
        cut
    }

    /// The Markdown source a row's surface draws, and the bytes the fold hides.
    pub(in crate::app) fn timeline_row_body_source(
        &mut self,
        row: &TimelineRow,
        revealed: bool,
        now: Instant,
    ) -> (Arc<str>, usize) {
        let cut = if self.row_body_folds(row) && !revealed {
            self.timeline_body_fold_cut(&row.id, row.last_sequence, row.body.as_str(), revealed)
        } else {
            row.body.len()
        };
        let head = row.body.get(..cut).unwrap_or(row.body.as_str());
        let allow_throttle = self.timeline_markdown_allow_throttle(row);
        let is_active_streaming_row = self.streaming_row_state.as_ref().is_some_and(|state| {
            row.turn_id.as_deref() == Some(state.turn_id.as_str()) && state.row_id == row.id
        });
        let arriving = self.row_is_arriving(row);
        if is_active_streaming_row && !self.rendering_child_agent_timeline() {
            let smooth_enabled = self.timeline_smooth_motion_allowed();
            if let Some(paced) = self.timeline_streaming_pacer.resolve_source(
                row.id.as_str(),
                head,
                arriving,
                smooth_enabled,
                now,
            ) {
                return (paced, row.body.len() - head.len());
            }
        }
        let (source, _) = timeline_markdown_source_snapshot(
            &mut self.timeline_markdown_sources,
            row.id.as_str(),
            head,
            row.last_sequence,
            arriving,
            Instant::now(),
            allow_throttle,
        );
        if !self.rendering_child_agent_timeline() {
            self.timeline_streaming_pacer
                .note_displayed(row.id.as_str(), source.len());
        }
        (source, row.body.len() - head.len())
    }

    /// The reasoning body a row's surface draws, and the bytes the fold hides.
    ///
    /// Routed through the Markdown source snapshot like every other body, so a
    /// settled thought the reader opened is not copied into a fresh `Arc` on
    /// every frame it is on screen.
    pub(in crate::app) fn reasoning_row_body_source(
        &mut self,
        row: &TimelineRow,
        remaining: Option<&str>,
    ) -> (Option<Arc<str>>, usize) {
        let Some(source) = remaining else {
            return (None, 0);
        };
        let total_bytes = source.len();
        let revealed = self.reasoning_body_revealed(row);
        let cut = if self.row_body_folds(row) && !revealed {
            self.timeline_body_fold_cut(&row.id, row.last_sequence, source, revealed)
        } else {
            total_bytes
        };
        let head = source.get(..cut).unwrap_or(source);
        let arriving = self.row_is_arriving(row);
        let (source, _) = timeline_markdown_source_snapshot(
            &mut self.timeline_markdown_sources,
            &format!("thought:{}:remaining", row.id),
            head,
            row.last_sequence,
            arriving,
            Instant::now(),
            false,
        );
        (Some(source), total_bytes - head.len())
    }

    /// Whether the row is the one the streaming throttle is pacing.
    pub(in crate::app) fn timeline_markdown_allow_throttle(&self, row: &TimelineRow) -> bool {
        self.streaming_row_state.as_ref().is_some_and(|state| {
            row.turn_id.as_deref() == Some(state.turn_id.as_str())
                && state.row_id == row.id
                && state.body_len == row.body.len()
        })
    }

    /// Open or fold a settled body.
    ///
    /// The click changes the row's height, so the turn's measurement is
    /// invalidated under a captured anchor, which keeps the reader's place
    /// while the row grows or shrinks under them.
    pub(in crate::app) fn toggle_timeline_row_body(
        &mut self,
        row_id: String,
        turn_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        // The reader asked to see more (or less) of one body. That is an
        // instruction about the row they are on, not about the live edge:
        // following the bottom would grow the row upward and lift the text they
        // were reading out of view, and the anchor is not even captured while
        // following. Leave the follow, keep the screen, and let the row change
        // below the anchor.
        if self.timeline_follow.following_bottom {
            self.timeline_follow.set_following_bottom(false);
        }
        self.timeline_smooth_scroll.cancel();
        self.capture_timeline_scroll_anchor();
        let revealed = self.timeline_row_body_revealed(&row_id);
        self.timeline_body.reveal.insert(row_id, !revealed);
        if let Some(turn_id) = turn_id {
            self.invalidate_timeline_turn_measurement(&turn_id);
        }
        self.rebuild_timeline_sizes();
        cx.notify();
    }

    /// The control that opens a folded body, or folds it back.
    pub(in crate::app) fn timeline_body_reveal_control(
        &mut self,
        row: &TimelineRow,
        hidden_bytes: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let revealed = self.timeline_row_body_revealed(&row.id);
        let label = if revealed {
            self.strings().agent_show_less_message
        } else {
            self.strings().agent_show_full_message
        };
        let selector = format!("timeline-body-reveal:{}", row.id);
        let toggle_id = row.id.clone();
        let turn_id = row.turn_id.clone();
        let (click_session_id, click_child_session_id) = self.disclosure_click_session_target();
        let debug_selector = selector.clone();
        h_flex()
            .id(selector)
            .debug_selector(move || debug_selector.clone())
            .w_full()
            .min_w_0()
            .mt(px(TIMELINE_BODY_REVEAL_CONTROL_GAP))
            .items_center()
            .gap_1()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                // The press belongs to the control. A press that starts the
                // window-level text selection instead resolves its anchor
                // against the body this click is about to open, and the reader
                // is left looking at a selection they never made.
                gpui_base::GlobalState::suppress_text_selection(cx);
                cx.stop_propagation();
            })
            .child(
                Icon::new(if revealed {
                    IconName::ChevronUp
                } else {
                    IconName::ChevronDown
                })
                .size(px(12.0))
                .flex_none(),
            )
            .child(SharedString::from(if hidden_bytes > 0 {
                // The hint belongs to the folded shape: an opened body hides
                // nothing, and "0 B" beside "Show less" is noise.
                format!(
                    "{label} · {}",
                    format_bytes(u64::try_from(hidden_bytes).unwrap_or(u64::MAX))
                )
            } else {
                label.to_string()
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.run_timeline_disclosure_action(
                    click_session_id.as_ref(),
                    click_child_session_id.as_ref(),
                    cx,
                    |this, cx| {
                        this.toggle_timeline_row_body(toggle_id.clone(), turn_id.clone(), cx);
                    },
                );
            }))
            .into_any_element()
    }

    /// Shared body text for a markdown row.
    ///
    /// `MarkdownInput` takes an `Arc<str>`, so handing it `row.body.clone()`
    /// copies the whole message twice per frame per visible row. Reusing one
    /// allocation also lets the markdown view settle on a pointer comparison
    /// instead of a full memcmp when nothing changed.
    pub(in crate::app) fn timeline_markdown_source(
        &mut self,
        row: &TimelineRow,
    ) -> (Arc<str>, i64) {
        let allow_throttle = self.timeline_markdown_allow_throttle(row);
        let arriving = self.row_is_arriving(row);
        timeline_markdown_source_snapshot(
            &mut self.timeline_markdown_sources,
            row.id.as_str(),
            row.body.as_str(),
            row.last_sequence,
            arriving,
            Instant::now(),
            allow_throttle,
        )
    }

    /// Throttled Markdown source for the expanded live reasoning body.
    ///
    /// The live body has no `TimelineRow`; without this it would hand the whole
    /// growing thought to a `MarkdownView` on every frame, forcing a background
    /// reparse (and a document re-apply that resets selection) at animation
    /// cadence. Reusing the row snapshot cache keeps the expanded thought on the
    /// same time/byte window as every other streaming Markdown surface.
    pub(in crate::app) fn timeline_live_reasoning_source(
        &mut self,
        turn_id: &str,
        body: &str,
    ) -> (Arc<str>, i64) {
        timeline_markdown_source_snapshot(
            &mut self.timeline_markdown_sources,
            &format!("reasoning-live:{turn_id}"),
            body,
            i64::try_from(body.len()).unwrap_or(i64::MAX),
            true,
            Instant::now(),
            true,
        )
    }

    pub(in crate::app) fn rendering_child_agent_timeline(&self) -> bool {
        self.child_agent_render_session.is_some()
    }

    pub(in crate::app) fn active_timeline(&self) -> &TimelineModel {
        self.child_agent_render_session
            .as_ref()
            .and_then(|session_id| self.child_agent_timelines.get(session_id.as_str()))
            .map(|state| &state.timeline)
            .unwrap_or(&self.timeline)
    }

    /// Refresh the id → position lookup when the timeline identity moved on.
    pub(in crate::app) fn sync_timeline_item_index(&self) {
        let mut index = self.timeline_item_index.borrow_mut();
        index.sync(&self.timeline);
    }

    pub(in crate::app) fn timeline_row_latest_item(
        &self,
        row: &TimelineRow,
    ) -> Option<&vibex_core::TimelineItem> {
        if self.rendering_child_agent_timeline() {
            // A child Agent's timeline is read through the rail rather than
            // through a borrowed view, so it has no item index behind it. Its
            // items are ordered by sequence and a row keeps the sequences of
            // the two items it can name, so the newest item behind the row is
            // resolved by binary search instead of by scanning the child's
            // whole timeline once per row — which is quadratic work on exactly
            // the long subagent runs the rail exists to show.
            let timeline = self.active_timeline();
            let referenced = |item: &&vibex_core::TimelineItem| {
                row.item_ids.iter().any(|id| id == item.id.as_str())
            };
            return timeline_item_at_sequence(&timeline.items, row.last_sequence)
                .filter(referenced)
                .or_else(|| {
                    timeline_item_at_sequence(&timeline.items, row.first_sequence)
                        .filter(referenced)
                })
                .or_else(|| {
                    row.item_ids
                        .iter()
                        .filter_map(|id| timeline.items.iter().find(|item| item.id.as_str() == id))
                        .max_by_key(|item| item.sequence)
                });
        }
        self.sync_timeline_item_index();
        let index = self.timeline_item_index.borrow();
        row.item_ids
            .iter()
            .filter_map(|id| index.positions.get(id).copied())
            .filter_map(|position| self.timeline.items.get(position))
            .max_by_key(|item| item.sequence)
    }

    pub(in crate::app) fn timeline_row_timestamp(&self, row: &TimelineRow) -> Option<i64> {
        self.timeline_row_latest_item(row)
            .map(|item| item.timestamp_ms)
    }

    /// The horizontal insets this view's session content keeps from the pane
    /// edges.
    ///
    /// The pane width comes from the surface's own prepaint, so the timeline
    /// list, the composer and every content column between them resolve their
    /// inset from one measurement instead of each guessing its own.
    pub(in crate::app) fn session_content_insets(&self) -> SessionContentInsets {
        session_content_insets(
            self.timeline_layout_width,
            self.timeline_list_padding_top_px,
            self.ui_state.session.turn_preview_rail,
        )
    }

    /// The content box the first-layout estimator sizes its rows against.
    ///
    /// The last pane width minus the session inset, limited by the same session
    /// cap as the rendered row. Before the first prepaint, use the content cap.
    pub(in crate::app) fn estimated_timeline_content_width(&self) -> f32 {
        timeline_content_width(
            self.timeline_layout_width,
            session_content_max_width(self.ui_state.session.content_width),
            self.session_content_insets().horizontal,
        )
    }

    /// Wrapped columns the first-layout estimator may assume for a row body.
    ///
    /// The estimate answers for the rows that have never reported an intrinsic
    /// height, so it has to follow the box they will be laid out in instead of
    /// a fixed column count. See [`estimated_chars_per_line`].
    pub(in crate::app) fn estimated_timeline_chars_per_line(&self) -> usize {
        estimated_chars_per_line(self.estimated_timeline_content_width())
    }

    /// The first-layout height of a user message's attachment strip.
    ///
    /// Pictures and files occupy separate rows, both wrapping inside the same
    /// 78% column as the bubble. Visible rows report their real height after
    /// layout; this only keeps the virtual list from starting the row a whole
    /// thumbnail short.
    pub(in crate::app) fn estimated_user_message_attachment_strip_height(
        &self,
        row: &TimelineRow,
    ) -> f32 {
        let attachments = self
            .timeline_row_latest_item(row)
            .and_then(|item| match &item.payload {
                vibex_core::TimelinePayload::UserMessage(message) => Some(&message.attachments),
                _ => None,
            });
        let Some(attachments) = attachments else {
            return 0.0;
        };
        let (images, files) =
            attachments
                .iter()
                .fold((0usize, 0usize), |(images, files), attachment| {
                    if message_attachment_is_image(attachment) {
                        (images + 1, files)
                    } else {
                        (images, files + 1)
                    }
                });
        if images == 0 && files == 0 {
            return 0.0;
        }
        let column_width =
            self.estimated_timeline_content_width() * USER_MESSAGE_COLUMN_WIDTH_RATIO;
        let mut height = 0.0;
        if images > 0 {
            let image_rows =
                user_message_attachment_rows(images, USER_MESSAGE_ATTACHMENT_TILE_PX, column_width);
            height += image_rows as f32 * USER_MESSAGE_ATTACHMENT_TILE_PX
                + (image_rows.saturating_sub(1) as f32) * USER_MESSAGE_ATTACHMENT_GAP_PX;
        }
        if files > 0 {
            if height > 0.0 {
                height += USER_MESSAGE_ATTACHMENT_GAP_PX;
            }
            let file_rows = user_message_attachment_rows(
                files,
                USER_MESSAGE_ATTACHMENT_FILE_WIDTH_PX,
                column_width,
            );
            height += file_rows as f32 * USER_MESSAGE_ATTACHMENT_FILE_HEIGHT_PX
                + (file_rows.saturating_sub(1) as f32) * USER_MESSAGE_ATTACHMENT_GAP_PX;
        }
        // The strip's own bottom inset plus the column gap.
        height + USER_MESSAGE_ATTACHMENT_GAP_PX
    }

    // Height estimation provides the first virtual-list layout. Visible turns
    // report their intrinsic height after layout so rich Markdown spacing does
    // not depend on this approximation.
    pub(in crate::app) fn estimated_timeline_row_height_projected(
        &self,
        row: &TimelineRow,
        conclusion: bool,
    ) -> f32 {
        let chars_per_line = self.estimated_timeline_chars_per_line();
        let rem_size = self.timeline_list_padding_top_px;
        let activity_row_height = timeline_activity::ROW_HEIGHT_REM * rem_size;
        // A user bubble hugs the row's 78% column, so its text wraps sooner.
        let bubble_chars_per_line = ((chars_per_line as f32) * USER_MESSAGE_COLUMN_WIDTH_RATIO)
            .floor()
            .max(16.0) as usize;
        // Detail blocks sit inside a card of their own, a little narrower than
        // the row body they belong to.
        let detail_chars_per_line = chars_per_line.saturating_sub(8).max(24);
        let payload = self.timeline_row_latest_item(row).map(|item| &item.payload);
        if row.kind == TimelineRowKind::ToolCall
            && let Some(frame) = self.timeline_phone_frame(row)
        {
            let expanded = self
                .timeline_command_expansion
                .get(&row.id)
                .copied()
                .unwrap_or(true);
            return if expanded {
                let available_width =
                    (self.estimated_timeline_content_width() - 2.0 * rem_size).max(0.0);
                activity_row_height
                    + timeline_phone::estimated_frame_body_height(
                        frame.width,
                        frame.height,
                        available_width,
                        rem_size,
                    )
            } else {
                activity_row_height
            };
        }
        if matches!(
            row.kind,
            TimelineRowKind::FileOperation | TimelineRowKind::ToolCall
        ) && let Some(image_path) = self.timeline_viewed_image_path_for_row(row, payload)
        {
            let expanded = self
                .timeline_command_expansion
                .get(&row.id)
                .copied()
                .unwrap_or(true);
            return if expanded {
                let available_width =
                    (self.estimated_timeline_content_width() - 2.0 * rem_size).max(0.0);
                activity_row_height
                    + timeline_image::estimated_preview_body_height(
                        self.cached_timeline_image_intrinsic_size(&image_path),
                        available_width,
                        rem_size,
                    )
            } else {
                activity_row_height
            };
        }
        match row.kind {
            TimelineRowKind::UserMessage => {
                let editing = self
                    .inline_user_message_edit
                    .as_ref()
                    .is_some_and(|edit| edit.matches(&row.id, self.selected_session_id.as_ref()));
                let folded = (!editing)
                    .then(|| folded_user_message_body(&row.body))
                    .flatten();
                let revealed = self.is_user_message_expanded(&row.id);
                let visible_body = match folded {
                    Some(folded) if !revealed => folded.preview,
                    _ => row.body.as_str(),
                };
                let delegated = !editing
                    && matches!(
                        payload,
                        Some(vibex_core::TimelinePayload::UserMessage(message))
                            if bot_wiring::bot_delegated_input_attribution(Some(&message.provenance))
                                .is_some()
                    );
                let lines = estimated_wrapped_lines(visible_body, bubble_chars_per_line) as f32;
                // bubble padding + text + gap + always-reserved hover action row
                let mut base_height = lines * 24.0 + 20.0 + 4.0 + 26.0;
                if folded.is_some() {
                    base_height += USER_MESSAGE_FOLD_TOGGLE_HEIGHT_PX;
                }
                if delegated {
                    base_height += BOT_DELEGATED_EYEBROW_HEIGHT_PX;
                }
                if editing {
                    base_height + 40.0
                } else {
                    base_height + self.estimated_user_message_attachment_strip_height(row)
                }
            }
            TimelineRowKind::AgentMessage => {
                let (visible_body, hidden_body_bytes) = self.visible_row_body(row);
                // A windowed body is measured by its table, not by its prose:
                // the table is what the timeline lays out, and scaling the prose
                // instead would put the body's own length back into every frame.
                let body_windowed =
                    !self.row_is_arriving(row) && self.timeline_body_windowed(visible_body);
                let mut height = self.timeline_body_drawn_height(
                    row,
                    visible_body,
                    chars_per_line,
                    body_windowed,
                ) + 8.0;
                if visible_body.contains("](") && !body_windowed {
                    height += 30.0;
                }
                if conclusion && !self.row_is_arriving(row) {
                    // Answer metadata and hover actions share one footer row.
                    height += 36.0;
                }
                if hidden_body_bytes > 0
                    || (self.timeline_row_body_revealed(&row.id) && self.row_body_folds(row))
                {
                    height += TIMELINE_BODY_REVEAL_CONTROL_HEIGHT;
                }
                height
            }
            TimelineRowKind::Reasoning => {
                if row.body.is_empty() {
                    4.0
                } else if self.reasoning_row_open(&row.id) {
                    // A windowed body costs the window rather than the thought:
                    // the estimate has to see the same cap the renderer clips
                    // to, or a streaming thought would keep reserving the height
                    // its window no longer draws.
                    let (_, remaining) = reasoning_source_parts(&row.body);
                    match self.reasoning_window(row.streaming, remaining) {
                        Some(height) => height + 4.0,
                        None => {
                            let (visible, hidden) = self.visible_reasoning_body(row, remaining);
                            let visible = visible.unwrap_or_default();
                            let body_windowed =
                                !self.row_is_arriving(row) && self.timeline_body_windowed(visible);
                            let mut height = self.timeline_body_drawn_height(
                                row,
                                visible,
                                chars_per_line,
                                body_windowed,
                            ) + 4.0;
                            if hidden > 0
                                || (self.reasoning_body_revealed(row) && self.row_body_folds(row))
                            {
                                height += TIMELINE_BODY_REVEAL_CONTROL_HEIGHT;
                            }
                            height
                        }
                    }
                } else {
                    28.0
                }
            }
            TimelineRowKind::Error => {
                let text = if row.body.is_empty() {
                    &row.title
                } else {
                    &row.body
                };
                let lines = estimated_wrapped_lines(text, chars_per_line) as f32;
                if conclusion {
                    lines * 24.0 + 25.0
                } else {
                    16.0 + lines * 20.0
                }
            }
            TimelineRowKind::GitNotice
            | TimelineRowKind::SystemNotice
            | TimelineRowKind::PermissionResolution
            | TimelineRowKind::ElicitationResolution
            | TimelineRowKind::UiSurfaceAction => 24.0,
            TimelineRowKind::UiSurface => {
                let Some(vibex_core::TimelinePayload::UiSurface(surface)) = payload else {
                    return 64.0;
                };
                self.estimated_ui_surface_height(row, surface)
            }
            TimelineRowKind::PermissionRequest => {
                let Some(vibex_core::TimelinePayload::PermissionRequest(request)) = payload else {
                    return 24.0;
                };
                let mut height = 37.0 + 20.0;
                let lower_labels = request
                    .details
                    .iter()
                    .map(|detail| detail.label.to_ascii_lowercase())
                    .collect::<Vec<_>>();
                if let Some(index) = lower_labels
                    .iter()
                    .position(|label| matches!(label.as_str(), "command" | "cmd" | "args" | "cwd"))
                {
                    height += estimated_pre_block_height(&request.details[index].value) + 8.0;
                }
                if let Some(index) = lower_labels.iter().position(|label| label.contains("env")) {
                    height +=
                        (estimated_wrapped_lines(&request.details[index].value, chars_per_line)
                            as f32)
                            * 20.0
                            + 16.0
                            + 8.0;
                }
                height += 8.0;
                for detail in &request.details {
                    height += (estimated_wrapped_lines(&detail.value, detail_chars_per_line)
                        as f32)
                        * 20.0
                        + 6.0;
                }
                if row.pending_permission
                    && request.status == vibex_core::PermissionRequestStatus::Pending
                {
                    height += 12.0 + 28.0;
                }
                height
            }
            TimelineRowKind::ElicitationRequest => {
                let Some(vibex_core::TimelinePayload::ElicitationRequest(request)) = payload else {
                    return 48.0;
                };
                if !elicitation_request_is_pending(row, request) {
                    return self.estimated_settled_elicitation_height(row, request);
                }
                let mut height = 88.0
                    + (estimated_wrapped_lines(&request.message, detail_chars_per_line) as f32)
                        * 20.0
                    + 44.0;
                for field in &request.fields {
                    height += 30.0;
                    if field.description.is_some() {
                        height += 20.0;
                    }
                    height += match &field.kind {
                        ElicitationFieldKind::Text { options, .. } if !options.is_empty() => {
                            options.len().max(1).div_ceil(2) as f32 * 48.0
                        }
                        ElicitationFieldKind::MultiSelect { options, .. } => {
                            options.len().max(1).div_ceil(2) as f32 * 48.0
                        }
                        ElicitationFieldKind::Text { .. }
                        | ElicitationFieldKind::Number { .. }
                        | ElicitationFieldKind::Integer { .. } => 38.0,
                        ElicitationFieldKind::Boolean { .. }
                        | ElicitationFieldKind::Unsupported { .. } => 32.0,
                    };
                }
                height
            }
            TimelineRowKind::Command
                if self.ui_state.session.enhanced_command_execution_display =>
            {
                let Some(vibex_core::TimelinePayload::Command(command)) = payload else {
                    return 40.0;
                };
                let expanded = self
                    .timeline_command_expansion
                    .get(&row.id)
                    .copied()
                    .unwrap_or(false);
                if !expanded {
                    return 40.0;
                }
                // Terminal card body plus the cwd meta row and section padding.
                let terminal_block = ToolCardDetailBlock::Terminal {
                    command: command.command.clone(),
                    cwd: None,
                    output: timeline_tool_detail::output(
                        command.raw_extension.as_ref(),
                        command.output_summary.as_deref(),
                        command.exit_code,
                    ),
                    exit_code: command.exit_code,
                    failed: command.status == vibex_core::CommandStatus::Failed,
                    in_progress: command.status == vibex_core::CommandStatus::Started,
                };
                let mut height = 40.0 + terminal_block.estimated_height(chars_per_line) + 24.0;
                if command.cwd.is_some() {
                    height += 20.0;
                }
                height
            }
            TimelineRowKind::FileOperation
                if self.ui_state.session.enhanced_file_operation_display
                    && matches!(payload, Some(TimelinePayload::FileOperation(operation)) if file_operation_has_diff(operation) || self.timeline_row_detail_pending(row)) =>
            {
                if self
                    .timeline_command_expansion
                    .get(&row.id)
                    .copied()
                    .unwrap_or(false)
                {
                    activity_row_height + 320.0
                } else {
                    activity_row_height
                }
            }
            TimelineRowKind::ImageGeneration => {
                let Some(vibex_core::TimelinePayload::ImageGeneration(_)) = payload else {
                    return 40.0;
                };
                let expanded = self
                    .timeline_command_expansion
                    .get(&row.id)
                    .copied()
                    .unwrap_or(false);
                if expanded { 312.0 } else { 40.0 }
            }
            TimelineRowKind::Command
            | TimelineRowKind::FileOperation
            | TimelineRowKind::ToolCall
            | TimelineRowKind::WebSearch
            | TimelineRowKind::Collaboration
            | TimelineRowKind::Plan
            | TimelineRowKind::TodoUpdate
            | TimelineRowKind::Retry => {
                let projection = tool_card_projection(row, payload);
                let mut height = activity_row_height;
                let expanded = (!projection.details.is_empty() || projection.details_pending)
                    && self
                        .timeline_command_expansion
                        .get(&row.id)
                        .copied()
                        .unwrap_or(false);
                if expanded {
                    let mono_font_size = f32::from(theme::scaled_font_size(
                        self.ui_state.appearance.code_font.size,
                        self.ui_state.appearance.window_scale_percent,
                    ));
                    let activity_chars_per_line = ((self.estimated_timeline_content_width()
                        - 3.75 * rem_size)
                        / (mono_font_size * 0.6))
                        .floor()
                        .max(1.0) as usize;
                    height += rem_size * 0.5;
                    for (index, block) in projection.details.iter().enumerate() {
                        if index > 0 {
                            height += rem_size * 0.5;
                        }
                        height += block.estimated_activity_height(
                            activity_chars_per_line,
                            rem_size,
                            mono_font_size,
                            self.view_session()
                                .map(|session| session.workspace_root.as_str()),
                        );
                    }
                    if row.file_path.is_some()
                        && !(row.kind == TimelineRowKind::FileOperation
                            && self.ui_state.session.enhanced_file_operation_display)
                    {
                        height += rem_size * 2.0;
                    }
                }
                height
            }
        }
    }

    /// First-layout height for a settled elicitation row: the two-line summary
    /// while closed, the question plus one row per recorded answer once open.
    pub(in crate::app) fn estimated_settled_elicitation_height(
        &self,
        row: &TimelineRow,
        request: &ElicitationRequest,
    ) -> f32 {
        let expanded = self
            .timeline_command_expansion
            .get(&row.id)
            .copied()
            .unwrap_or(false);
        let resolution = self.elicitation_resolution_for_request(request.id.as_str());
        let answers = elicitation_answer_summaries(request, resolution.as_ref());
        if !expanded {
            let mut height = 24.0;
            if !request.message.trim().is_empty() {
                height += 20.0;
            }
            if !answers.is_empty() {
                height += 20.0;
            }
            return height;
        }
        let mut height = 24.0
            + (estimated_wrapped_lines(
                &request.message,
                self.estimated_timeline_chars_per_line()
                    .saturating_sub(8)
                    .max(24),
            ) as f32)
                * 20.0;
        if request
            .description
            .as_deref()
            .is_some_and(|description| !description.trim().is_empty())
        {
            height += 20.0;
        }
        if !answers.is_empty() {
            // Section rule + one label/value pair per recorded answer.
            height += 8.0 + answers.len() as f32 * 40.0;
        } else if elicitation_resolution_status(request, resolution.as_ref()).0
            != Some(ElicitationResolutionAction::Accept)
        {
            height += 20.0;
        }
        height
    }

    pub(in crate::app) fn estimated_process_activity_group_height(
        &self,
        turn: &TimelineConversationTurn,
        group: &TimelineProcessActivityGroup,
    ) -> f32 {
        let mut height = timeline_activity::SUMMARY_HEIGHT_REM * self.timeline_list_padding_top_px;
        let expanded = timeline_activity::group_open(
            turn,
            group,
            self.timeline_command_expansion.get(&group.id).copied(),
            self.ui_state.session.auto_collapse_tool_calls,
        );
        let Some(rows) = turn
            .process_rows
            .get(group.start_row..group.end_row)
            .filter(|_| expanded)
        else {
            return height;
        };
        height += self.timeline_list_padding_top_px * 0.25;
        for row in rows {
            height += self.estimated_timeline_row_height_projected(row, false);
        }
        height
    }

    pub(in crate::app) fn estimated_timeline_process_rows_height(
        &mut self,
        turn: &TimelineConversationTurn,
    ) -> f32 {
        let units = self.timeline_process_units(turn);
        units
            .iter()
            .map(|unit| {
                // The memoized unit carries the estimate it was built with, but
                // a measurement can land afterwards without moving the shape
                // fingerprint — a settled unit is revised in place, and the
                // revision it settles at is not the one the walk stamped. Read
                // the measurement the way the run layout does, so the reserved
                // extent and the painted one agree.
                cached_timeline_process_unit_height(
                    self.timeline_process_unit_heights.get(&unit.id),
                    unit.revision,
                    unit.streaming,
                )
                .unwrap_or(unit.estimated_height)
                    + TIMELINE_PROCESS_UNIT_GAP
            })
            .sum()
    }

    /// Fingerprint of every input the process-unit walk reads.
    ///
    /// The walk is memoized against this, so the key has to stay cheap: prepaint
    /// asks for the units on every frame the turn is painted, and a key that
    /// walks the rows would reintroduce O(process rows) work per frame — the very
    /// cost the memo exists to remove. [`Self::timeline_turn_shape_key`] is the
    /// turn's O(1) shape digest (row and group counts, disclosures, display
    /// preferences) and is what the layout signature is already memoized
    /// against. It deliberately excludes `last_sequence` and body lengths, which
    /// move with every streamed chunk: a key that saw those would miss on every
    /// frame of a streaming turn and rebuild the rows the memo is holding.
    ///
    /// Two inputs that key does not carry still change the walk:
    ///
    /// - which timeline the turn came from. A child Agent's rail preview can
    ///   hold a turn id the workbench turn shares, and reusing one for the other
    ///   would paint a preview's rows into the main conversation.
    /// - the derived column count the walk's first-layout estimates wrap
    ///   against, so a pane resize reflows the units even though no row moved.
    pub(in crate::app) fn timeline_process_units_signature(
        &self,
        turn: &TimelineConversationTurn,
    ) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.rendering_child_agent_timeline().hash(&mut hasher);
        self.child_agent_render_session
            .as_ref()
            .map(VibexSessionId::as_str)
            .hash(&mut hasher);
        self.estimated_timeline_chars_per_line().hash(&mut hasher);
        let process_expansion = self.timeline_process_expansion.get(&turn.id).copied();
        self.timeline_turn_shape_key(turn, process_expansion)
            .hash(&mut hasher);
        hasher.finish()
    }

    /// The units a turn's process section paints, in order.
    ///
    /// Runs of tool activity collapse into one summary row and a command pairs
    /// with the permission prompt that follows it, so the painted unit — not
    /// the raw row — is what the estimator, the renderer and the windowed run
    /// all have to agree on. They share this list rather than repeating the
    /// walk.
    ///
    /// The walk is O(process rows) and mints a unit — and its id string — for
    /// every row, while the renderer and the estimator each ask for the list on
    /// every frame the turn is painted. A turn that carries a whole session's
    /// work therefore rebuilt the same units twice per frame for a shape that
    /// had not moved. The list is retained by turn and only rebuilt when
    /// [`Self::timeline_process_units_signature`] moves — and that key is O(1)
    /// by design, so an unchanged turn costs a hash rather than a walk.
    pub(in crate::app) fn timeline_process_units(
        &mut self,
        turn: &TimelineConversationTurn,
    ) -> Rc<Vec<TimelineProcessUnit>> {
        let signature = self.timeline_process_units_signature(turn);
        if let Some((cached_signature, units)) = self.timeline_process_units_cache.get(&turn.id)
            && *cached_signature == signature
        {
            return units.clone();
        }
        let enhanced_command_display = self.ui_state.session.enhanced_command_execution_display;
        let pairs_commands = enhanced_command_display && !self.rendering_child_agent_timeline();
        let process_activity_groups =
            timeline_process_activity_groups_for_display(turn, enhanced_command_display);
        let mut units = Vec::new();
        let mut row_index = 0;
        let mut group_index = 0;
        while row_index < turn.process_rows.len() {
            if turn
                .process_rows
                .get(row_index)
                .is_some_and(|row| row.kind == TimelineRowKind::UiSurface)
            {
                row_index += 1;
                continue;
            }
            while process_activity_groups
                .get(group_index)
                .is_some_and(|group| group.end_row <= row_index)
            {
                group_index += 1;
            }
            if pairs_commands
                && let (Some(command_row), Some(permission_row)) = (
                    turn.process_rows.get(row_index),
                    turn.process_rows.get(row_index + 1),
                )
                && self.command_permission_rows_are_linked(command_row, permission_row)
            {
                let permission_height = self
                    .permission_request_ref_for_row(permission_row)
                    .map(|request| {
                        if permission_request_is_pending(permission_row, request) {
                            92.0
                        } else {
                            48.0
                        }
                    })
                    .unwrap_or(48.0);
                units.push(TimelineProcessUnit {
                    rows: row_index..row_index + 2,
                    id: command_row.id.clone(),
                    revision: command_row.last_sequence.max(permission_row.last_sequence),
                    streaming: false,
                    estimated_height: cached_timeline_process_unit_height(
                        self.timeline_process_unit_heights.get(&command_row.id),
                        command_row.last_sequence.max(permission_row.last_sequence),
                        false,
                    )
                    .unwrap_or_else(|| {
                        self.estimated_timeline_row_height_projected(command_row, false)
                            + permission_height
                    }),
                    kind: TimelineProcessUnitKind::CommandPair,
                });
                row_index += 2;
                continue;
            }
            let group = process_activity_groups.get(group_index).filter(|group| {
                group.start_row == row_index
                    && group.end_row <= turn.process_rows.len()
                    && group.end_row > group.start_row
            });
            if let Some(group) = group {
                let last_sequence = turn.process_rows[group.start_row..group.end_row]
                    .iter()
                    .map(|row| row.last_sequence)
                    .max()
                    .unwrap_or_default();
                // A group's default disclosure may change without a tool delta
                // when commentary or a final answer arrives after it.
                let revision = last_sequence.saturating_mul(2).saturating_add(i64::from(
                    timeline_activity::group_open(
                        turn,
                        group,
                        self.timeline_command_expansion.get(&group.id).copied(),
                        self.ui_state.session.auto_collapse_tool_calls,
                    ),
                ));
                units.push(TimelineProcessUnit {
                    rows: group.start_row..group.end_row,
                    id: group.id.clone(),
                    revision,
                    streaming: false,
                    estimated_height: cached_timeline_process_unit_height(
                        self.timeline_process_unit_heights.get(&group.id),
                        revision,
                        false,
                    )
                    .unwrap_or_else(|| self.estimated_process_activity_group_height(turn, group)),
                    kind: TimelineProcessUnitKind::Group(group.clone()),
                });
                row_index = group.end_row;
                group_index += 1;
            } else {
                let row = &turn.process_rows[row_index];
                let arriving = self.prose_row_is_arriving(row);
                let revision = self.timeline_process_row_revision(turn, row);
                units.push(TimelineProcessUnit {
                    rows: row_index..row_index + 1,
                    id: row.id.clone(),
                    revision,
                    streaming: arriving,
                    estimated_height: cached_timeline_process_unit_height(
                        self.timeline_process_unit_heights.get(&row.id),
                        revision,
                        arriving,
                    )
                    .unwrap_or_else(|| self.estimated_timeline_row_height_projected(row, false)),
                    kind: TimelineProcessUnitKind::Row,
                });
                row_index += 1;
            }
        }
        let units = Rc::new(units);
        self.timeline_process_units_cache
            .insert(turn.id.clone(), (signature, units.clone()));
        units
    }

    /// The height and origin of every unit, measured where it has been
    /// measured and estimated where it has not.
    pub(in crate::app) fn timeline_process_run_layout(
        &self,
        units: &[TimelineProcessUnit],
    ) -> (Arc<Vec<Pixels>>, Arc<Vec<Pixels>>) {
        let mut sizes = Vec::with_capacity(units.len());
        for unit in units {
            let height = cached_timeline_process_unit_height(
                self.timeline_process_unit_heights.get(&unit.id),
                unit.revision,
                unit.streaming,
            )
            .unwrap_or(unit.estimated_height);
            sizes.push(px(height.max(1.0)));
        }
        let mut origins = Vec::with_capacity(sizes.len());
        let mut origin = px(0.0);
        for (index, size) in sizes.iter().enumerate() {
            origins.push(origin);
            origin += *size;
            if index + 1 < sizes.len() {
                origin += px(TIMELINE_PROCESS_UNIT_GAP);
            }
        }
        (Arc::new(sizes), Arc::new(origins))
    }

    /// Records what the windowed run measured, so the units it did not build
    /// this frame keep a real height instead of an estimate.
    ///
    /// The layout width is stamped with the measurement: the run's units are
    /// built before the surface reports its width for the frame, so this is the
    /// box the pane had while the unit was laid out. It is what lets the settle
    /// rule tell a one-box reparse from a reflow (see
    /// [`stable_process_unit_height`]).
    pub(in crate::app) fn record_timeline_process_unit_heights(
        &mut self,
        units: &[TimelineProcessUnit],
        measurements: &[(usize, f32)],
        cx: &mut Context<Self>,
    ) {
        let layout_width = self.timeline_layout_width;
        let mut changed = false;
        for (index, measured) in measurements {
            let Some(unit) = units.get(*index) else {
                continue;
            };
            if !measured.is_finite() || *measured <= 0.0 {
                continue;
            }
            let measured = measured.ceil().max(1.0);
            let current = self.timeline_process_unit_heights.get(&unit.id).copied();
            let settled = settle_timeline_process_unit_height(
                current,
                unit.revision,
                measured,
                unit.streaming,
                layout_width,
            );
            // The revision and the box are refreshed even when the height did
            // not move, so the layout lookup keeps matching — but a chunk that
            // only advanced the revision must not ask for another frame.
            let moved =
                current.is_none_or(|current| (current.height - settled.height).abs() >= 1.0);
            self.timeline_process_unit_heights
                .insert(unit.id.clone(), settled);
            changed |= moved;
        }
        if changed {
            cx.notify();
        }
    }

    /// The unit holding the find bar's pending reveal — or the permission
    /// alert's pending reveal — built even when it falls outside the window so
    /// the target can still be scrolled to.
    pub(in crate::app) fn timeline_process_pinned_unit(
        &self,
        turn: &TimelineConversationTurn,
        units: &[TimelineProcessUnit],
    ) -> Option<usize> {
        let pending = self
            .pending_permission_reveal_item_id
            .as_deref()
            .or(self.pending_session_search_reveal_item_id.as_deref())?;
        units.iter().position(|unit| {
            turn.process_rows[unit.rows.clone()].iter().any(|row| {
                std::iter::once(row)
                    .chain(turn.subagent_descendants(row))
                    .any(|row| row.item_ids.iter().any(|id| id == pending))
            })
        })
    }

    /// Paints one unit of a turn's process section.
    pub(in crate::app) fn render_timeline_process_unit(
        &mut self,
        turn: &TimelineConversationTurn,
        unit: &TimelineProcessUnit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rows = &turn.process_rows[unit.rows.clone()];
        let live_turn = self.activity_turn_is_live(turn);
        let element = match &unit.kind {
            TimelineProcessUnitKind::CommandPair => {
                self.render_command_execution_card(&rows[0], rows.get(1), live_turn, window, cx)
            }
            TimelineProcessUnitKind::Group(group) => {
                self.render_process_activity_group(turn, group, rows, window, cx)
            }
            TimelineProcessUnitKind::Row => {
                self.render_timeline_row(&rows[0], turn, None, None, window, cx)
            }
        };
        let element = if !self.rendering_child_agent_timeline()
            && let Some(first_row) = rows.first()
            && first_row.kind != TimelineRowKind::AgentMessage
        {
            let smooth_enabled = self.timeline_smooth_motion_allowed()
                && !self.timeline_disclosure_animating
                && self.timeline_disclosure_settle_frames == 0;
            let entrance = self.timeline_live_row_entrances.observe(
                first_row.id.as_str(),
                live_turn,
                smooth_enabled,
                cx.background_executor().now(),
                motion::speed_scale(),
            );
            crate::timeline_motion::apply_live_row_entrance(element, entrance)
        } else {
            element
        };
        self.highlight_session_search_rows(rows, element, cx)
    }

    pub(in crate::app) fn estimated_timeline_turn_height_projected(
        &mut self,
        turn: &TimelineConversationTurn,
        explicit_process_expansion: Option<bool>,
    ) -> f32 {
        let mut height = 40.0;
        let chars_per_line = self.estimated_timeline_chars_per_line();
        if let Some(user_row) = turn.user_row.as_ref() {
            height += self.estimated_timeline_row_height_projected(user_row, false) + 12.0;
        }
        let has_response = !turn.process_rows.is_empty()
            || turn.conclusion_row.is_some()
            || !timeline_turn_finished(turn);
        if has_response {
            if !turn.process_rows.is_empty() || !timeline_turn_finished(turn) {
                height += 28.0 + 12.0;
            }
            let process_expanded = timeline_turn_process_expanded(turn, explicit_process_expansion);
            if process_expanded {
                height += self.estimated_timeline_process_rows_height(turn);
            }
            for ui_row in turn
                .process_rows
                .iter()
                .filter(|row| row.kind == TimelineRowKind::UiSurface)
            {
                height += self.estimated_timeline_row_height_projected(ui_row, false) + 12.0;
            }
            if let Some(conclusion_row) = timeline_turn_conclusion_row(turn) {
                height += self.estimated_timeline_row_height_projected(conclusion_row, true) + 12.0;
            } else if !timeline_turn_finished(turn) {
                let timeline_has_live_reasoning = self.ui_state.session.reasoning_display_mode
                    == ReasoningDisplayMode::Timeline
                    && turn
                        .process_rows
                        .iter()
                        .any(|row| row.kind == TimelineRowKind::Reasoning && row.streaming);
                if !timeline_has_live_reasoning {
                    let live_reasoning_height = turn
                        .live_status
                        .as_deref()
                        .filter(|_| {
                            self.ui_state.session.reasoning_display_mode
                                == ReasoningDisplayMode::LatestAtBottom
                        })
                        .map(|body| {
                            let key = format!("reasoning-live:{}", turn.id);
                            if self.reasoning_row_open(&key) {
                                // The bottom panel draws the same live body the
                                // timeline does, so it is held to the same
                                // window while the Agent is still thinking.
                                let (_, remaining) = reasoning_source_parts(body);
                                match self.reasoning_window(true, remaining) {
                                    Some(height) => height + 4.0,
                                    None => {
                                        estimated_markdown_body_height(body, chars_per_line) + 4.0
                                    }
                                }
                            } else {
                                28.0
                            }
                        })
                        .unwrap_or(34.0);
                    height += live_reasoning_height;
                }
            }
        }
        if turn.complete {
            let expanded = self
                .timeline_file_changes_expansion
                .get(&turn.id)
                .copied()
                .unwrap_or(false);
            let file_count = self.agent_turn_file_changes_cached(turn).files.len();
            if file_count > 0 {
                let visible_count = if expanded {
                    file_count
                } else {
                    file_count.min(TURN_FILE_CHANGES_VISIBLE_COUNT)
                };
                // Card header + file rows + action footer + surrounding turn gap.
                height += 42.0 + visible_count as f32 * 36.0 + 42.0 + 12.0;
            }
        }
        height.max(72.0)
    }

    pub(in crate::app) fn render_inline_user_message_editor(
        &mut self,
        message_id: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let attachments = self
            .inline_user_message_edit
            .as_ref()
            .map(|edit| edit.attachments.as_slice())
            .unwrap_or_default();
        let raw_text = self.user_message_edit_input.read(cx).value().to_string();
        let (_, submitted_attachments) = composer_submission_payload(&raw_text, attachments);
        let can_submit = !raw_text.trim().is_empty() || !submitted_attachments.is_empty();
        let pending = self.agent_action_pending
            || self
                .inline_user_message_edit
                .as_ref()
                .is_some_and(|edit| self.session_turn_pending(&edit.source_session_id));
        let geometry_entity = cx.entity().downgrade();
        v_flex()
            .w_full()
            .min_w_0()
            .gap_2()
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .on_prepaint(move |bounds, _, cx| {
                        let _ = geometry_entity.update(cx, |this, cx| {
                            if let Some(edit) = this.inline_user_message_edit.as_mut()
                                && edit.geometry.input_bounds != Some(bounds)
                            {
                                edit.geometry.input_bounds = Some(bounds);
                                cx.notify();
                            }
                        });
                    })
                    .capture_action(cx.listener(|this, _: &InputBackspace, window, cx| {
                        this.capture_user_message_inline_attachment_edit(
                            InlineAttachmentEdit::Backspace,
                            window,
                            cx,
                        )
                    }))
                    .capture_action(cx.listener(|this, _: &InputDelete, window, cx| {
                        this.capture_user_message_inline_attachment_edit(
                            InlineAttachmentEdit::Delete,
                            window,
                            cx,
                        )
                    }))
                    .capture_action(cx.listener(|this, _: &InputMoveLeft, window, cx| {
                        this.capture_user_message_inline_attachment_edit(
                            InlineAttachmentEdit::Left,
                            window,
                            cx,
                        )
                    }))
                    .capture_action(cx.listener(|this, _: &InputMoveRight, window, cx| {
                        this.capture_user_message_inline_attachment_edit(
                            InlineAttachmentEdit::Right,
                            window,
                            cx,
                        )
                    }))
                    .capture_action(cx.listener(|this, _: &InputPaste, window, cx| {
                        this.capture_user_message_edit_paste(window, cx)
                    }))
                    .child(
                        Textarea::new(&self.user_message_edit_input)
                            .appearance(false)
                            .w_full()
                            .disabled(pending),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_end()
                    .gap_1()
                    .child(
                        Button::new(format!("cancel-inline-message-edit:{message_id}"))
                            .xsmall()
                            .ghost()
                            .compact()
                            .h(px(26.0))
                            .icon(IconName::Close)
                            .label(locale::text("Cancel", "取消", "取消"))
                            .disabled(pending)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cancel_inline_user_message_edit(cx)
                            })),
                    )
                    .child(
                        Button::new(format!("submit-inline-message-edit:{message_id}"))
                            .xsmall()
                            .primary()
                            .compact()
                            .h(px(26.0))
                            .icon(IconName::Check)
                            .label(locale::text("Send", "发送", "傳送"))
                            .disabled(pending || !can_submit)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.submit_inline_user_message_edit(window, cx)
                            })),
                    ),
            )
            .into_any_element()
    }

    pub(in crate::app) fn resolve_user_message_row_metadata<'a>(
        &'a self,
        row: &TimelineRow,
    ) -> (
        &'a [MessageAttachment],
        UserMessageDelivery,
        &'a [VibexUseMention],
        Option<vibex_core::MessageProvenance>,
    ) {
        let (attachments, delivery, mentions, provenance) = if self.rendering_child_agent_timeline()
        {
            self.timeline_row_latest_item(row)
                .and_then(|item| match &item.payload {
                    vibex_core::TimelinePayload::UserMessage(message) => Some((
                        message.attachments.as_slice(),
                        message.delivery,
                        message.mentions.as_slice(),
                        Some(message.provenance.clone()),
                    )),
                    _ => None,
                })
                .unwrap_or((&[][..], UserMessageDelivery::default(), &[][..], None))
        } else {
            self.sync_timeline_item_index();
            let position = {
                let timeline_item_index = self.timeline_item_index.borrow();
                row.item_ids
                    .iter()
                    .filter_map(|item_id| timeline_item_index.positions.get(item_id).copied())
                    .find(|&position| {
                        matches!(
                            self.timeline.items.get(position).map(|item| &item.payload),
                            Some(vibex_core::TimelinePayload::UserMessage(_))
                        )
                    })
            };
            position
                .and_then(|position| self.timeline.items.get(position))
                .and_then(|item| match &item.payload {
                    vibex_core::TimelinePayload::UserMessage(message) => Some((
                        message.attachments.as_slice(),
                        message.delivery,
                        message.mentions.as_slice(),
                        Some(message.provenance.clone()),
                    )),
                    _ => None,
                })
                .unwrap_or((&[][..], UserMessageDelivery::default(), &[][..], None))
        };
        let optimistic = self.optimistic_user_message_for_row(row);
        let attachments = if attachments.is_empty() {
            optimistic
                .map(|message| message.attachments.as_slice())
                .unwrap_or(attachments)
        } else {
            attachments
        };
        let mentions = if mentions.is_empty() {
            optimistic
                .map(|message| message.mentions.as_slice())
                .unwrap_or(mentions)
        } else {
            mentions
        };
        let provenance =
            provenance.or_else(|| optimistic.map(|message| message.provenance.clone()));
        (attachments, delivery, mentions, provenance)
    }

    pub(in crate::app) fn render_user_message_row(
        &mut self,
        row: &TimelineRow,
        turn_id: Option<&str>,
        turn: UserMessageTurnState,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.rendering_child_agent_timeline() {
            return self.render_child_agent_user_message_row(row, cx);
        }
        let (has_attachments, delivery, mentions, provenance) = {
            let (attachments, delivery, mentions, provenance) =
                self.resolve_user_message_row_metadata(row);
            (
                !attachments.is_empty(),
                delivery,
                mentions.to_vec(),
                provenance,
            )
        };
        let row_locator = self.user_message_row_attachment_locator(row);
        let copy_text = row.body.clone();
        let copy_entity = cx.weak_entity();
        let copy_locator = row_locator.clone();
        let copy_mentions = mentions.clone();
        let edit_locator = row_locator.clone();
        let timestamp = self.timeline_row_timestamp(row);
        let locale = self.resolved_locale();
        let editing = self
            .inline_user_message_edit
            .as_ref()
            .is_some_and(|edit| edit.matches(&row.id, self.selected_session_id.as_ref()));
        let search_highlight = self.session_search_highlight_for_rows(std::slice::from_ref(row));
        let search_highlight_active = search_highlight.is_some();
        let delegated = (!editing)
            .then(|| bot_wiring::bot_delegated_input_attribution(provenance.as_ref()))
            .flatten();
        let folded = (!editing)
            .then(|| folded_user_message_body(&row.body))
            .flatten();
        let expanded = self.is_user_message_expanded(&row.id) || search_highlight_active;
        let visible_body = match folded {
            Some(folded) if !expanded => folded.preview.to_string(),
            _ => row.body.clone(),
        };
        let body_max_width = if delegated.is_some() {
            self.bot_delegated_user_message_body_max_width()
        } else {
            self.user_message_body_max_width()
        };
        let attachment_strip = if editing || !has_attachments {
            None
        } else {
            self.render_user_message_attachment_strip(row, &row.body, cx)
        };
        // The Agent sets a reaction explicitly through vibex_react. It is read
        // from the hidden notice the tool wrote, so it appears only when the
        // Agent decided to react and survives every later render. The feature
        // switch stops new reactions; it must not hide the ones already here.
        let reaction = (!editing)
            .then(|| user_message_reaction_from_items(&row.item_ids, &self.timeline.items))
            .flatten();
        let inline_content = if editing {
            self.render_inline_user_message_editor(&row.id, cx)
        } else {
            let body_el = self.render_user_message_inline_content(
                row,
                visible_body,
                &mentions,
                search_highlight,
                body_max_width,
                cx,
            );
            let inline_translation = self.render_row_inline_translation(&row.id, cx);
            let body_with_translation = if let Some(translation) = inline_translation {
                v_flex()
                    .min_w_0()
                    .max_w_full()
                    .when_some(body_max_width, |this, width| this.max_w(px(width)))
                    .child(body_el)
                    .child(translation)
                    .into_any_element()
            } else {
                body_el
            };
            if let Some(folded) = folded
                && !search_highlight_active
            {
                let fold_toggle =
                    self.render_user_message_fold_toggle(&row.id, turn_id, folded, expanded, cx);
                v_flex()
                    .min_w_0()
                    .max_w_full()
                    .when_some(body_max_width, |this, width| this.max_w(px(width)))
                    .child(body_with_translation)
                    .child(fold_toggle)
                    .into_any_element()
            } else {
                body_with_translation
            }
        };
        // A `/goal` prompt is an ordinary message with a badge. The badge and
        // the delivery mark share the bubble's lower-edge reaction region, so
        // the body keeps the full content width and wrapped lines stay aligned.
        // Edit mode swaps the bubble for the inline editor, which carries
        // neither mark.
        let goal_message = parse_slash_command_invocation(&row.body)
            .is_some_and(|(name, _)| name.eq_ignore_ascii_case("goal"));
        let edge_reactions = if editing {
            None
        } else {
            render_user_message_edge_reactions(&row.id, delivery, goal_message, reaction, cx)
        };
        let hover_group: SharedString = format!("timeline-user-{}", row.id).into();
        let edit_text = row.body.clone();
        let edit_turn_id = turn_id.unwrap_or(&row.id).to_string();
        let edit_row_id = row.id.clone();
        let edit_source_session_id = self.selected_session_id.clone();
        let edit_user_sequence = row.first_sequence;
        let edit_source_end_sequence = self.timeline.authoritative_end_sequence;
        let edit_action_state = user_message_edit_action_state(
            turn.latest,
            turn.complete,
            self.timeline.needs_authoritative_refetch,
            self.selected_agent_session_state(),
            self.agent_action_pending
                || self
                    .selected_session_id
                    .as_ref()
                    .is_some_and(|session_id| self.session_turn_pending(session_id)),
        );
        let menu_entity = cx.weak_entity();
        let menu_context = UserMessageMenuContext {
            row: row.clone(),
            row_id: row.id.clone(),
            session_id: self.timeline.session_id.clone(),
            turn_id: turn_id.map(str::to_string),
            first_sequence: row.first_sequence,
            last_sequence: row.last_sequence,
            authoritative_end_sequence: edit_source_end_sequence.unwrap_or(row.last_sequence),
            latest_user_message: turn.latest,
            turn_complete: turn.complete,
            edit_action_state,
            row_is_live_view: self.timeline.session_id.as_ref() == self.view_session_id.as_ref(),
            child_session: self
                .child_agent_render_session
                .as_ref()
                .map(|session_id| session_id.as_str().to_string()),
            has_attachments,
            mentions: mentions.clone(),
            timestamp,
            foldable: folded.is_some(),
        };
        let user_bubble: AnyElement = if let Some((actor_bot_id, actor_bot_name)) = delegated {
            self.render_bot_delegated_user_message(
                &row.id,
                actor_bot_id,
                actor_bot_name,
                inline_content,
                edge_reactions,
                cx,
            )
        } else {
            render_user_message_bubble(
                inline_content,
                edge_reactions,
                cx.theme().muted,
                cx.theme().foreground,
                editing,
            )
            .into_any_element()
        };
        let forge_chips = self.render_user_message_forge_chips(&row.id, &row.body, cx);
        let content = v_flex()
            .id(row.id.clone())
            .min_w_0()
            .w(relative(USER_MESSAGE_COLUMN_WIDTH_RATIO))
            .items_end()
            .gap_1()
            .when_some(attachment_strip, |this, strip| this.child(strip))
            .child(user_bubble)
            .when_some(forge_chips, |this, chips| this.child(chips))
            .when(!editing, |this| {
                this.child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .opacity(0.0)
                        .group_hover(hover_group.clone(), |style| style.opacity(1.0))
                        .when_some(timestamp, |this, timestamp| {
                            this.child(format_timeline_hover_time(timestamp, locale))
                        })
                        .child(
                            Button::new(format!("copy-user-message:{}", row.id))
                                .xsmall()
                                .ghost()
                                .compact()
                                .size(px(24.0))
                                .icon(IconName::Copy)
                                .tooltip(locale::text("Copy", "复制", "複製"))
                                .on_click(move |_, _, cx| {
                                    let copy_item = user_message_clipboard_item_with_mentions(
                                        &copy_text,
                                        &copy_entity
                                            .upgrade()
                                            .map(|entity| {
                                                entity
                                                    .read(cx)
                                                    .resolve_user_message_attachments_for_locator(
                                                        &copy_locator,
                                                    )
                                            })
                                            .unwrap_or_default(),
                                        &copy_mentions,
                                    );
                                    cx.write_to_clipboard(copy_item);
                                }),
                        )
                        .when(
                            edit_action_state != UserMessageEditActionState::Hidden,
                            |this| {
                                this.child(
                                    Button::new(format!("edit-user-message:{}", row.id))
                                        .xsmall()
                                        .ghost()
                                        .compact()
                                        .size(px(24.0))
                                        .icon(Icon::default().path("icons/vibex/pencil.svg"))
                                        .tooltip(locale::text("Edit", "编辑", "編輯"))
                                        .disabled(
                                            edit_action_state
                                                != UserMessageEditActionState::Enabled,
                                        )
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            let (
                                                Some(source_session_id),
                                                Some(source_end_sequence),
                                            ) = (
                                                edit_source_session_id.clone(),
                                                edit_source_end_sequence,
                                            )
                                            else {
                                                return;
                                            };
                                            let edit_attachments = this
                                                .resolve_user_message_attachments_for_locator(
                                                    &edit_locator,
                                                );
                                            this.begin_inline_user_message_edit(
                                                edit_turn_id.clone(),
                                                edit_row_id.clone(),
                                                source_session_id,
                                                edit_user_sequence,
                                                source_end_sequence,
                                                edit_text.clone(),
                                                edit_attachments,
                                                mentions.clone(),
                                                window,
                                                cx,
                                            )
                                        })),
                                )
                            },
                        ),
                )
            });
        let content = if editing {
            content.into_any_element()
        } else {
            content
                .context_menu(move |menu, window, cx| {
                    let Some(entity) = menu_entity.upgrade() else {
                        return menu;
                    };
                    let menu_session_id = if menu_context.child_session.is_none() {
                        menu_context.session_id.clone()
                    } else {
                        None
                    };
                    entity.update(cx, |this, cx| {
                        this.with_session_view_for_render(menu_session_id.as_ref(), |this| {
                            this.build_user_message_context_menu(
                                menu,
                                window,
                                cx,
                                menu_entity.clone(),
                                menu_context.clone(),
                            )
                        })
                    })
                })
                .into_any_element()
        };
        div()
            .flex()
            .w_full()
            .justify_end()
            .group(hover_group.clone())
            .child(content)
            .into_any_element()
    }

    pub(in crate::app) fn render_child_agent_user_message_row(
        &mut self,
        row: &TimelineRow,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (has_attachments, mentions, provenance) = {
            let (attachments, _, mentions, provenance) =
                self.resolve_user_message_row_metadata(row);
            (!attachments.is_empty(), mentions.to_vec(), provenance)
        };
        let timestamp = self.timeline_row_timestamp(row);
        let search_highlight = self.session_search_highlight_for_rows(std::slice::from_ref(row));
        let search_highlight_active = search_highlight.is_some();
        let folded = folded_user_message_body(&row.body);
        let expanded = self.is_user_message_expanded(&row.id) || search_highlight_active;
        let visible_body = match folded {
            Some(folded) if !expanded => folded.preview.to_string(),
            _ => row.body.clone(),
        };
        let attachment_strip = if has_attachments {
            self.render_user_message_attachment_strip(row, &row.body, cx)
        } else {
            None
        };
        let body_el = self.render_user_message_inline_content(
            row,
            visible_body,
            &mentions,
            search_highlight,
            None,
            cx,
        );
        let inline_content = if let Some(folded) = folded
            && !search_highlight_active
        {
            let fold_toggle = self.render_user_message_fold_toggle(
                &row.id,
                row.turn_id.as_deref(),
                folded,
                expanded,
                cx,
            );
            v_flex()
                .min_w_0()
                .max_w_full()
                .child(body_el)
                .child(fold_toggle)
                .into_any_element()
        } else {
            body_el
        };
        let menu_entity = cx.weak_entity();
        let menu_context = UserMessageMenuContext {
            row: row.clone(),
            row_id: row.id.clone(),
            session_id: self.timeline.session_id.clone(),
            turn_id: row.turn_id.clone(),
            first_sequence: row.first_sequence,
            last_sequence: row.last_sequence,
            authoritative_end_sequence: self
                .timeline
                .authoritative_end_sequence
                .unwrap_or(row.last_sequence),
            latest_user_message: false,
            turn_complete: true,
            edit_action_state: UserMessageEditActionState::Hidden,
            row_is_live_view: false,
            child_session: self
                .child_agent_render_session
                .as_ref()
                .map(|session_id| session_id.as_str().to_string()),
            has_attachments,
            mentions,
            timestamp,
            foldable: folded.is_some(),
        };
        let user_bubble: AnyElement = if let Some((actor_bot_id, actor_bot_name)) =
            bot_wiring::bot_delegated_input_attribution(provenance.as_ref())
        {
            self.render_bot_delegated_user_message(
                &row.id,
                actor_bot_id,
                actor_bot_name,
                inline_content,
                None,
                cx,
            )
        } else {
            render_user_message_bubble(
                inline_content,
                None,
                cx.theme().muted,
                cx.theme().foreground,
                false,
            )
            .into_any_element()
        };
        let forge_chips = self.render_user_message_forge_chips(&row.id, &row.body, cx);
        let content = v_flex()
            .id(row.id.clone())
            .min_w_0()
            .w(relative(USER_MESSAGE_COLUMN_WIDTH_RATIO))
            .items_end()
            .gap_1()
            .when_some(attachment_strip, |this, strip| this.child(strip))
            .child(user_bubble)
            .when_some(forge_chips, |this, chips| this.child(chips));
        div()
            .flex()
            .w_full()
            .justify_end()
            .child(
                content
                    .context_menu(move |menu, window, cx| {
                        let Some(entity) = menu_entity.upgrade() else {
                            return menu;
                        };
                        entity.update(cx, |this, cx| {
                            this.build_user_message_context_menu(
                                menu,
                                window,
                                cx,
                                menu_entity.clone(),
                                menu_context.clone(),
                            )
                        })
                    })
                    .into_any_element(),
            )
            .into_any_element()
    }

    /// The pictures and files a user message carries, drawn above its bubble.
    ///
    /// Pictures keep one row above the files so a 64px square never wraps
    /// beside a long file card. Both rows end on the bubble's trailing edge,
    /// and an attachment the client cannot resolve is left out rather than
    /// drawn as a control that does nothing.
    pub(in crate::app) fn render_user_message_attachment_strip(
        &mut self,
        row: &TimelineRow,
        text: &str,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        enum StripEntry {
            UiQuote {
                index: usize,
                quote: vibex_core::UiSurfaceQuoteReference,
                action: UserMessageAttachmentAction,
            },
            Image {
                index: usize,
                attachment_index: usize,
                label: SharedString,
                action: UserMessageAttachmentAction,
                thumbnail_key: user_message_thumbnails::UserMessageThumbnailKey,
            },
            PastedText {
                index: usize,
                attachment_index: usize,
                label: SharedString,
                action: UserMessageAttachmentAction,
            },
            File {
                index: usize,
                label: SharedString,
                type_label: SharedString,
                action: UserMessageAttachmentAction,
            },
        }

        let workspace_root = self
            .view_session()
            .map(|session| session.workspace_root.clone());
        let locale = self.resolved_locale();
        let locator = self.user_message_row_attachment_locator(row);
        let entries = {
            let (attachments, _, _, _) = self.resolve_user_message_row_metadata(row);
            if attachments.is_empty() {
                return None;
            }
            let mut entries = Vec::with_capacity(attachments.len());
            for (index, (attachment_index, attachment)) in
                user_message_attachments_in_display_order(text, attachments)
                    .into_iter()
                    .enumerate()
            {
                let Some(action) = user_message_attachment_action_at(
                    attachment,
                    Some(attachment_index),
                    workspace_root.as_deref(),
                ) else {
                    continue;
                };
                if let Some(quote) = vibex_core::parse_ui_surface_quote_attachment(attachment) {
                    entries.push(StripEntry::UiQuote {
                        index,
                        quote,
                        action,
                    });
                } else if vibex_core::is_pasted_text_attachment(attachment) {
                    entries.push(StripEntry::PastedText {
                        index,
                        attachment_index,
                        label: SharedString::from(attachment.display_label().to_string()),
                        action,
                    });
                } else if message_attachment_is_image(attachment) {
                    let Some(thumbnail_key) = user_message_attachment_thumbnail_key(attachment)
                    else {
                        continue;
                    };
                    entries.push(StripEntry::Image {
                        index,
                        attachment_index,
                        label: SharedString::from(attachment.display_label().to_string()),
                        action,
                        thumbnail_key,
                    });
                } else {
                    entries.push(StripEntry::File {
                        index,
                        label: SharedString::from(attachment.display_label().to_string()),
                        type_label: user_message_attachment_type_label(attachment, locale),
                        action,
                    });
                }
            }
            entries
        };
        if entries.is_empty() {
            return None;
        }
        let entity = cx.weak_entity();
        let mut image_tiles = Vec::new();
        let mut file_cards: Vec<AnyElement> = Vec::new();
        for entry in entries {
            match entry {
                StripEntry::UiQuote {
                    index,
                    quote,
                    action,
                } => {
                    file_cards.push(
                        render_user_message_ui_quote_card(
                            &row.id,
                            index,
                            &quote,
                            action,
                            entity.clone(),
                            locale,
                            cx,
                        )
                        .into_any_element(),
                    );
                }
                StripEntry::PastedText {
                    index,
                    attachment_index,
                    label,
                    action,
                } => {
                    let summary_line = self
                        .resolve_user_message_attachment_at(&locator, attachment_index)
                        .and_then(|attachment| {
                            self.pasted_text_preview_cache
                                .get_or_load_attachment(&attachment)
                        })
                        .map(|snippet| snippet.summary_line)
                        .filter(|line| !line.is_empty())
                        .unwrap_or_else(|| {
                            locale::text_for(locale, "Pasted text", "粘贴文本", "貼上文字")
                                .to_string()
                        });
                    file_cards.push(render_user_message_pasted_text_card(
                        &row.id,
                        index,
                        attachment_index,
                        label,
                        SharedString::from(summary_line),
                        action,
                        locator.clone(),
                        entity.clone(),
                        locale,
                        cx,
                    ));
                }
                StripEntry::Image {
                    index,
                    attachment_index,
                    label,
                    action,
                    thumbnail_key,
                } => {
                    let Some(source) = self.user_message_attachment_thumbnail_for_row(
                        row,
                        attachment_index,
                        thumbnail_key,
                        cx,
                    ) else {
                        continue;
                    };
                    image_tiles.push(render_user_message_image_tile(
                        &row.id,
                        index,
                        label,
                        source,
                        action,
                        locator.clone(),
                        entity.clone(),
                        cx,
                    ));
                }
                StripEntry::File {
                    index,
                    label,
                    type_label,
                    action,
                } => {
                    file_cards.push(
                        render_user_message_file_card(
                            &row.id,
                            index,
                            label,
                            type_label,
                            action,
                            entity.clone(),
                            locale,
                            cx,
                        )
                        .into_any_element(),
                    );
                }
            }
        }
        if image_tiles.is_empty() && file_cards.is_empty() {
            return None;
        }
        let image_row = (!image_tiles.is_empty()).then(|| {
            h_flex()
                .w_full()
                .min_w_0()
                .flex_wrap()
                .justify_end()
                .gap(px(USER_MESSAGE_ATTACHMENT_GAP_PX))
                .children(image_tiles)
                .into_any_element()
        });
        let file_row = (!file_cards.is_empty()).then(|| {
            h_flex()
                .w_full()
                .min_w_0()
                .flex_wrap()
                .justify_end()
                .gap(px(USER_MESSAGE_ATTACHMENT_GAP_PX))
                .children(file_cards)
                .into_any_element()
        });
        Some(
            v_flex()
                .w_full()
                .items_end()
                .gap(px(USER_MESSAGE_ATTACHMENT_GAP_PX))
                .when_some(image_row, |this, row| this.child(row))
                .when_some(file_row, |this, row| this.child(row))
                .mb(px(USER_MESSAGE_ATTACHMENT_BUBBLE_GAP_PX))
                .into_any_element(),
        )
    }

    /// Resolve one message picture to a compact off-UI-thread thumbnail.
    ///
    /// Both materialized local files and fallback inline `data:` URIs decode
    /// and downscale off the UI thread into bounded BGRA `RenderImage`s cached
    /// in an LRU map rather than passing 4K sources into GPUI's unbounded
    /// `loading_assets` table. `None` means the source is unreadable or failed
    /// to decode, so the strip leaves that attachment to its inline label.
    #[cfg(test)]
    pub(in crate::app) fn user_message_attachment_thumbnail(
        &mut self,
        attachment: &MessageAttachment,
        cx: &mut Context<Self>,
    ) -> Option<UserMessageThumbnailSource> {
        let uri = attachment.uri.as_deref()?.trim();
        let key = if let Some(path) = attachment_local_path(uri) {
            user_message_thumbnails::UserMessageThumbnailKey::Path(PathBuf::from(path))
        } else if vibex_core::is_data_image_uri(uri) {
            user_message_thumbnails::UserMessageThumbnailKey::DataUri(user_message_data_uri_key(
                uri,
            ))
        } else {
            return None;
        };
        if let Some(state) = self.active_thumbnail_cache_mut().get_and_touch(&key) {
            return match state {
                user_message_thumbnails::UserMessageThumbnailState::Ready(image) => {
                    Some(UserMessageThumbnailSource::Ready(image))
                }
                user_message_thumbnails::UserMessageThumbnailState::Loading => {
                    Some(UserMessageThumbnailSource::Loading)
                }
                user_message_thumbnails::UserMessageThumbnailState::Failed => None,
            };
        }
        let input = match &key {
            user_message_thumbnails::UserMessageThumbnailKey::Path(path) => {
                user_message_thumbnails::UserMessageThumbnailDecodeInput::Path(path.clone())
            }
            user_message_thumbnails::UserMessageThumbnailKey::DataUri(_) => {
                user_message_thumbnails::UserMessageThumbnailDecodeInput::DataUri(uri.to_string())
            }
        };
        self.enqueue_user_message_thumbnail_decode(key, input, cx);
        Some(UserMessageThumbnailSource::Loading)
    }

    pub(in crate::app) fn user_message_attachment_thumbnail_for_row(
        &mut self,
        row: &TimelineRow,
        attachment_index: usize,
        key: user_message_thumbnails::UserMessageThumbnailKey,
        cx: &mut Context<Self>,
    ) -> Option<UserMessageThumbnailSource> {
        if let Some(state) = self.active_thumbnail_cache_mut().get_and_touch(&key) {
            return match state {
                user_message_thumbnails::UserMessageThumbnailState::Ready(image) => {
                    Some(UserMessageThumbnailSource::Ready(image))
                }
                user_message_thumbnails::UserMessageThumbnailState::Loading => {
                    Some(UserMessageThumbnailSource::Loading)
                }
                user_message_thumbnails::UserMessageThumbnailState::Failed => None,
            };
        }
        let input = match &key {
            user_message_thumbnails::UserMessageThumbnailKey::Path(path) => {
                user_message_thumbnails::UserMessageThumbnailDecodeInput::Path(path.clone())
            }
            user_message_thumbnails::UserMessageThumbnailKey::DataUri(_) => {
                let (attachments, _, _, _) = self.resolve_user_message_row_metadata(row);
                let uri = attachments
                    .get(attachment_index)
                    .and_then(|attachment| attachment.uri.as_deref())?
                    .trim()
                    .to_string();
                user_message_thumbnails::UserMessageThumbnailDecodeInput::DataUri(uri)
            }
        };
        self.enqueue_user_message_thumbnail_decode(key, input, cx);
        Some(UserMessageThumbnailSource::Loading)
    }

    pub(in crate::app) fn active_thumbnail_cache_target(&self) -> UserMessageThumbnailCacheTarget {
        if self.rendering_child_agent_timeline() {
            UserMessageThumbnailCacheTarget::ChildAgent
        } else {
            UserMessageThumbnailCacheTarget::Session(
                self.timeline
                    .session_id
                    .clone()
                    .or_else(|| self.view_session_id.clone()),
            )
        }
    }

    pub(in crate::app) fn active_thumbnail_cache_mut(
        &mut self,
    ) -> &mut user_message_thumbnails::UserMessageThumbnailCache {
        if self.rendering_child_agent_timeline() {
            &mut self.child_agent_thumbnail_cache
        } else {
            &mut self.view.user_message_thumbnail_cache
        }
    }

    pub(in crate::app) fn thumbnail_cache_for_target_mut(
        &mut self,
        target: &UserMessageThumbnailCacheTarget,
    ) -> Option<&mut user_message_thumbnails::UserMessageThumbnailCache> {
        match target {
            UserMessageThumbnailCacheTarget::ChildAgent => {
                Some(&mut self.child_agent_thumbnail_cache)
            }
            UserMessageThumbnailCacheTarget::Session(session_id) => match session_id.as_ref() {
                Some(session_id)
                    if self.timeline.session_id.as_ref() == Some(session_id)
                        || self.view_session_id.as_ref() == Some(session_id) =>
                {
                    Some(&mut self.view.user_message_thumbnail_cache)
                }
                Some(session_id) => self
                    .session_views
                    .get_mut(session_id.as_str())
                    .map(|view| &mut view.user_message_thumbnail_cache),
                None => Some(&mut self.view.user_message_thumbnail_cache),
            },
        }
    }

    pub(in crate::app) fn enqueue_user_message_thumbnail_decode(
        &mut self,
        key: user_message_thumbnails::UserMessageThumbnailKey,
        input: user_message_thumbnails::UserMessageThumbnailDecodeInput,
        cx: &mut Context<Self>,
    ) {
        let target = self.active_thumbnail_cache_target();
        let (admitted, retired) = self
            .active_thumbnail_cache_mut()
            .enqueue_or_start(key, input);
        self.retire_render_images_with_cx(retired, cx);
        if let Some(request) = admitted {
            self.spawn_user_message_thumbnail_decode(target, request, cx);
        }
    }

    pub(in crate::app) fn spawn_user_message_thumbnail_decode(
        &mut self,
        target: UserMessageThumbnailCacheTarget,
        request: user_message_thumbnails::QueuedThumbnailDecode,
        cx: &mut Context<Self>,
    ) {
        let key = request.key.clone();
        let generation = request.generation;
        let input = request.input;
        let decode_task = cx
            .background_executor()
            .spawn(async move { user_message_thumbnails::decode_user_message_thumbnail(&input) });
        let finish_target = target.clone();
        let finish_key = key.clone();
        let task = cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let decoded = decode_task.await;
                let _ = entity.update(cx, |this, cx| {
                    this.finish_user_message_thumbnail_decode(
                        finish_target,
                        finish_key,
                        generation,
                        decoded,
                        cx,
                    );
                });
            },
        );
        if let Some(cache) = self.thumbnail_cache_for_target_mut(&target) {
            cache.attach_task(key, task);
        }
    }

    pub(in crate::app) fn finish_user_message_thumbnail_decode(
        &mut self,
        target: UserMessageThumbnailCacheTarget,
        key: user_message_thumbnails::UserMessageThumbnailKey,
        generation: u64,
        decoded: Option<Arc<RenderImage>>,
        cx: &mut Context<Self>,
    ) {
        let Some(cache) = self.thumbnail_cache_for_target_mut(&target) else {
            if let Some(image) = decoded {
                self.preview_texture_graveyard.push(image);
            }
            return;
        };
        let (changed, next, retired) = cache.complete(&key, generation, decoded);
        self.retire_render_images_with_cx(retired, cx);
        if let Some(next_request) = next {
            self.spawn_user_message_thumbnail_decode(target.clone(), next_request, cx);
        }
        if !changed {
            return;
        }
        match target {
            UserMessageThumbnailCacheTarget::ChildAgent => {
                if let Some(rail) = self.child_agent_rail_view.as_ref() {
                    rail.update(cx, |_, cx| cx.notify());
                } else {
                    cx.notify();
                }
            }
            UserMessageThumbnailCacheTarget::Session(Some(session_id)) => {
                if let Some(surface) = self.timeline_surface_views.get(session_id.as_str()) {
                    surface.update(cx, |_, cx| cx.notify());
                } else {
                    self.notify_timeline_surface_views_only(cx);
                }
            }
            UserMessageThumbnailCacheTarget::Session(None) => {
                self.notify_timeline_surface_views_only(cx);
            }
        }
    }

    /// The definite width this view's user message bodies may wrap at.
    ///
    /// The child-agent panel tracks its own width, and a timeline that has not
    /// painted yet has none, so both stay uncapped.
    pub(in crate::app) fn user_message_body_max_width(&self) -> Option<f32> {
        if self.rendering_child_agent_timeline() {
            return None;
        }
        user_message_body_max_width(
            self.timeline_layout_width?,
            session_content_max_width(self.ui_state.session.content_width),
            self.session_content_insets().horizontal,
        )
    }

    /// The definite width a bot-delegated user message body may wrap at.
    ///
    /// Delegated bubbles reserve horizontal space for the left accent bar and
    /// its flex gap, so they wrap slightly narrower than regular user pills.
    pub(in crate::app) fn bot_delegated_user_message_body_max_width(&self) -> Option<f32> {
        if self.rendering_child_agent_timeline() {
            return None;
        }
        bot_delegated_user_message_body_max_width(
            self.timeline_layout_width?,
            session_content_max_width(self.ui_state.session.content_width),
            self.session_content_insets().horizontal,
        )
    }

    /// Whether a foldable user message row is currently expanded to show its
    /// full body.
    pub(in crate::app) fn is_user_message_expanded(&self, row_id: &str) -> bool {
        self.timeline_command_expansion
            .get(row_id)
            .copied()
            .unwrap_or(false)
    }

    /// Expand or collapse a long user message bubble.
    ///
    /// Shares [`Self::timeline_command_expansion`] with the other timeline
    /// disclosures, so the turn's layout signature and height estimate both
    /// invalidate without jumping the scroll position.
    pub(in crate::app) fn toggle_user_message_expansion(
        &mut self,
        row_id: String,
        turn_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let expanded = self.is_user_message_expanded(&row_id);
        self.set_timeline_disclosure(row_id, turn_id.as_deref(), !expanded);
        cx.notify();
    }

    /// The disclosure footer inside a long user message bubble that reveals
    /// the folded tail or collapses it back to its preview.
    pub(in crate::app) fn render_user_message_fold_toggle(
        &self,
        row_id: &str,
        turn_id: Option<&str>,
        folded: FoldedUserMessageBody<'_>,
        expanded: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let label =
            user_message_fold_toggle_label(expanded, folded.hidden_lines, folded.hidden_chars);
        let selector = format!("user-message-fold-toggle:{row_id}");
        let debug_selector = selector.clone();
        let toggle_id = row_id.to_string();
        let toggle_turn_id = turn_id.map(str::to_string);
        let (click_session_id, click_child_session_id) = self.disclosure_click_session_target();
        h_flex()
            .id(selector)
            .debug_selector(move || debug_selector.clone())
            .w_full()
            .min_w_0()
            .mt(px(TIMELINE_BODY_REVEAL_CONTROL_GAP))
            .items_center()
            .gap_1()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .hover(|style| style.text_color(cx.theme().foreground))
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                // Keep a toggle press from starting a window-level text
                // selection across the bubble that is about to change height.
                gpui_base::GlobalState::suppress_text_selection(cx);
                cx.stop_propagation();
            })
            .child(
                Icon::new(if expanded {
                    IconName::ChevronUp
                } else {
                    IconName::ChevronDown
                })
                .size(px(12.0))
                .flex_none(),
            )
            .child(label)
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.run_timeline_disclosure_action(
                    click_session_id.as_ref(),
                    click_child_session_id.as_ref(),
                    cx,
                    |this, cx| {
                        this.toggle_user_message_expansion(
                            toggle_id.clone(),
                            toggle_turn_id.clone(),
                            cx,
                        );
                    },
                );
            }))
            .into_any_element()
    }

    pub(in crate::app) fn render_agent_message_row(
        &mut self,
        row: &TimelineRow,
        conversation_conclusion: bool,
        content_before_actions: Option<AnyElement>,
        answer_metadata: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let search_highlight = self.session_search_highlight_for_rows(std::slice::from_ref(row));
        // A settled body travels as its head until the reader asks for the
        // rest, so the surface lays out a screenful of prose instead of a whole
        // report. The cut belongs to the row's revision, not to the frame.
        let body_revealed = self.timeline_row_body_revealed(&row.id);
        let (markdown_source, hidden_body_bytes) =
            self.timeline_row_body_source(row, body_revealed, cx.background_executor().now());
        // A body past the viewport allowance is read through a chunk table of
        // its own: what it costs stops following its length, so the fold
        // allowance above only decides how much of a message the reader sees.
        // A body still arriving keeps one surface — its table would be re-cut
        // on every chunk that lands.
        let body_windowed =
            !self.row_is_arriving(row) && self.timeline_body_windowed(&markdown_source);
        let windowed_body = body_windowed.then(|| {
            self.render_windowed_body(row, markdown_source.clone(), search_highlight.clone(), cx)
        });
        // An opened body is always collapsible again: the control is the way
        // back even when the surface draws the whole of it. A body that is not
        // folded has nothing behind the control, so a windowed body alone does
        // not carry one.
        let context_foldable = hidden_body_bytes > 0 || (body_revealed && self.row_body_folds(row));
        let body_reveal_control =
            context_foldable.then(|| self.timeline_body_reveal_control(row, hidden_body_bytes, cx));
        let markdown_view = (!body_windowed).then(|| {
            let arriving = self.row_is_arriving(row);
            let annotated_source = self.annotate_session_markdown_source(
                &format!("markdown-annotated:{}", row.id),
                markdown_source.as_ref(),
                row.last_sequence,
                arriving,
            );
            let image_plugin = self.session_image_plugin(cx.weak_entity());
            let token_plugin = self.inline_token_markdown_plugin(
                cx.weak_entity(),
                Arc::new(BTreeMap::new()),
                None,
                cx,
            );
            let surface_id = format!("markdown:{}", row.id);
            let markdown_state = self.markdown_text_state(
                &surface_id,
                &annotated_source,
                search_highlight.as_ref(),
                arriving,
                cx,
            );
            let underlines =
                self.render_surface_translation_underlines(&surface_id, &markdown_state, cx);
            let reply_card_plugin = self.reply_card_markdown_plugin(cx.weak_entity(), arriving);
            let markdown_entity = cx.weak_entity();
            let text_view = session_markdown_text_view(
                &markdown_state,
                MarkdownPresentation::Agent,
                cx,
                image_plugin,
                Some(token_plugin),
                Some(reply_card_plugin),
                move |url, _, window, cx| {
                    let _ = markdown_entity
                        .update(cx, |this, cx| this.open_markdown_link(url, "", window, cx));
                },
            );
            (text_view, underlines)
        });
        let inline_translation = self.render_row_inline_translation(&row.id, cx);
        let timestamp = conversation_conclusion
            .then(|| self.timeline_row_timestamp(row))
            .flatten();
        let locale = self.resolved_locale();
        let hover_group: SharedString = format!("timeline-conclusion-{}", row.id).into();
        let fork_sequence = row.last_sequence;
        // A timeline row names its own cut, so it forks that sequence instead
        // of sending the tip sentinel the sidebar row uses.
        let fork_source_session_id = self.selected_session_id.clone();
        let fork_disabled = self.agent_action_pending
            || self.fork_session_pending
            || self.timeline.needs_authoritative_refetch;
        let scroll_to_user_message_turn_id = row.turn_id.clone();
        let show_answer_actions = !self.rendering_child_agent_timeline()
            && show_agent_answer_actions(conversation_conclusion, row);
        let action_session_id = self.timeline.session_id.clone();
        let answer_actions = if show_answer_actions {
            agent_answer_actions(timestamp.is_some())
                .filter_map(|action| match action {
                    AgentAnswerAction::Copy => {
                        // The surface draws a folded body as its head and a
                        // windowed one a chunk at a time, so the clipboard reads
                        // the row rather than the surface: what the reader
                        // copies is what the row says.
                        let copy_row_id = row.id.clone();
                        let copy_session_id = action_session_id.clone();
                        Some(
                            Button::new(format!("copy-conclusion:{}", row.id))
                                .xsmall()
                                .ghost()
                                .compact()
                                .size(px(24.0))
                                .icon(IconName::Copy)
                                .tooltip(locale::text("Copy", "复制", "複製"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.with_session_view_for_render(
                                        copy_session_id.as_ref(),
                                        |this| {
                                            this.copy_timeline_row_body(&copy_row_id, cx);
                                        },
                                    );
                                }))
                                .into_any_element(),
                        )
                    }
                    AgentAnswerAction::ScrollToUserMessage => {
                        scroll_to_user_message_turn_id.clone().map(|turn_id| {
                            let scroll_session_id = action_session_id.clone();
                            Button::new(format!("scroll-to-user-message:{}", row.id))
                                .xsmall()
                                .ghost()
                                .compact()
                                .size(px(24.0))
                                .icon(Icon::default().path("icons/vibex/arrow-to-top.svg"))
                                .tooltip(locale::text(
                                    "Scroll to User Message",
                                    "滚动到用户消息",
                                    "捲動到使用者訊息",
                                ))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.with_session_view_for_render(
                                        scroll_session_id.as_ref(),
                                        |this| {
                                            this.scroll_to_timeline_turn_top(&turn_id, cx);
                                        },
                                    );
                                }))
                                .into_any_element()
                        })
                    }
                    AgentAnswerAction::Fork => {
                        let fork_source_session_id = fork_source_session_id.clone();
                        Some(
                            Button::new(format!("fork-conclusion:{}", row.id))
                                .xsmall()
                                .ghost()
                                .compact()
                                .size(px(24.0))
                                .icon(Icon::default().path("icons/vibex/git-branch.svg"))
                                .tooltip(locale::text("Fork", "分叉会话", "分支會話"))
                                .disabled(fork_disabled)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    if let Some(source_session_id) = fork_source_session_id.clone()
                                    {
                                        this.fork_session_at(
                                            source_session_id,
                                            fork_sequence,
                                            window,
                                            cx,
                                        )
                                    }
                                }))
                                .into_any_element(),
                        )
                    }
                    AgentAnswerAction::Timestamp => timestamp.map(|timestamp| {
                        div()
                            .ml_1()
                            .text_xs()
                            .font_features(tabular_numerals())
                            .text_color(cx.theme().muted_foreground)
                            .child(format_timeline_hover_time(timestamp, locale))
                            .into_any_element()
                    }),
                })
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let markdown_toc_control = (!self.row_is_arriving(row)
            && !self.rendering_child_agent_timeline())
        .then(|| render_assistant_markdown_toc_popover(row, cx))
        .flatten();
        let show_answer_footer = answer_metadata.is_some() || show_answer_actions;
        let menu_entity = cx.weak_entity();
        let menu_context = AgentMessageMenuContext {
            row: row.clone(),
            row_id: row.id.clone(),
            session_id: self.timeline.session_id.clone(),
            turn_id: row.turn_id.clone(),
            last_sequence: row.last_sequence,
            streaming: self.row_is_arriving(row),
            foldable: context_foldable,
            row_is_live_view: self.timeline.session_id.as_ref() == self.view_session_id.as_ref(),
            child_session: self
                .child_agent_render_session
                .as_ref()
                .map(|session_id| session_id.as_str().to_string()),
            timestamp: self.timeline_row_timestamp(row),
        };
        let content = v_flex()
            .id(row.id.clone())
            .w_full()
            .min_w_0()
            .gap_1()
            .py_1()
            .when(conversation_conclusion, |this| {
                this.group(hover_group.clone())
            })
            .when_some(markdown_toc_control, |this, toc| {
                this.child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .justify_end()
                        .mb_0p5()
                        .child(toc),
                )
            })
            .when_some(markdown_view, |this, (body, underlines)| {
                this.child(
                    div()
                        .relative()
                        .w_full()
                        .min_w_0()
                        .child(body)
                        .when_some(underlines, |this, overlay| this.child(overlay)),
                )
            })
            .when_some(windowed_body, |this, body| this.child(body))
            .when_some(inline_translation, |this, translation| {
                this.child(translation)
            })
            .when_some(body_reveal_control, |this, control| {
                this.child(div().w_full().min_w_0().child(control))
            })
            .when_some(content_before_actions, |this, content| {
                this.child(div().w_full().min_w_0().mt_2().child(content))
            })
            .when(show_answer_footer, |this| {
                this.child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .mt_2()
                        .when_some(answer_metadata, |this, metadata| {
                            this.child(div().min_w_0().flex_1().child(metadata))
                        })
                        .when(show_answer_actions, |this| {
                            this.child(
                                h_flex()
                                    .flex_none()
                                    .items_center()
                                    .gap_1()
                                    .opacity(0.0)
                                    .group_hover(hover_group.clone(), |style| style.opacity(1.0))
                                    .children(answer_actions),
                            )
                        }),
                )
            });
        content
            .context_menu(move |menu, window, cx| {
                let Some(entity) = menu_entity.upgrade() else {
                    return menu;
                };
                let menu_session_id = if menu_context.child_session.is_none() {
                    menu_context.session_id.clone()
                } else {
                    None
                };
                entity.update(cx, |this, cx| {
                    this.with_session_view_for_render(menu_session_id.as_ref(), |this| {
                        this.build_agent_message_context_menu(
                            menu,
                            window,
                            cx,
                            menu_entity.clone(),
                            menu_context.clone(),
                        )
                    })
                })
            })
            .into_any_element()
    }

    /// Whether a row's reasoning body is drawn open.
    ///
    /// The reader's own answer outranks everything else: a row they expanded or
    /// collapsed keeps that state for the rest of the turn. Without one, the
    /// "expand reasoning by default" preference decides for every row,
    /// including a thought the Agent is still on. Nothing opens itself: a
    /// running thought arrives in a window only because the reader — or that
    /// preference — opened it, so turning the preference off really does leave
    /// the timeline collapsed.
    pub(in crate::app) fn reasoning_row_open(&self, row_id: &str) -> bool {
        match self.reasoning_expansion.get(row_id).copied() {
            Some(explicit) => explicit,
            None => self.ui_state.session.reasoning_expanded_by_default,
        }
    }

    /// Whether a thought that is still arriving is drawn in the fixed window.
    ///
    /// This decides the shape of an open body, not whether it opens: only a
    /// body that is still arriving is windowed, and only while the reader's
    /// expansion mode asks for a window. A thought the Agent has finished with
    /// is not growing any more, so it always opens in full.
    pub(in crate::app) fn live_reasoning_uses_window(&self, streaming: bool) -> bool {
        streaming
            && self.ui_state.session.reasoning_expansion_mode == ReasoningExpansionMode::Window
    }

    /// Flip a reasoning row between open and closed.
    ///
    /// `open` is the state the caller drew the row in, which is not always the
    /// state [`Self::reasoning_row_open`] would report back: a running thought
    /// the reader left open keeps its shape while it settles, so the click on
    /// it has to mean "close this" rather than "open it again".
    pub(in crate::app) fn toggle_reasoning_expansion(
        &mut self,
        row_id: String,
        turn_id: Option<String>,
        open: bool,
        cx: &mut Context<Self>,
    ) {
        self.hold_timeline_for_disclosure(turn_id.as_deref(), !open);
        self.set_reasoning_expanded(row_id, turn_id.as_deref(), !open);
        if let Some(turn_id) = turn_id
            && let Some(session_id) = self.timeline.session_id.clone()
            && let Some(pending) = self
                .pending_timeline_turn_measurements
                .get_mut(session_id.as_str())
        {
            pending.retain(|_, entry| entry.turn_id != turn_id);
        }
        cx.notify();
    }

    /// Captures the owning session target for a timeline disclosure click:
    /// `None` for the read-only child-agent rail (whose disclosures live on the
    /// primary view and remeasure the child scroller), or the currently
    /// borrowed session id otherwise (covering main, Side Chat, and split
    /// Session Group panes).
    pub(in crate::app) fn disclosure_click_session_target(
        &self,
    ) -> (Option<VibexSessionId>, Option<VibexSessionId>) {
        if let Some(child_session_id) = self.child_agent_render_session.clone() {
            (None, Some(child_session_id))
        } else {
            (self.timeline.session_id.clone(), None)
        }
    }

    /// Runs a timeline disclosure mutation against the `SessionView` that
    /// rendered the clicked row so secondary panes (Side Chat, Session Groups)
    /// update their own expansion state without mutating the main session, and
    /// remeasures any child-agent rail `MessageScroller` whose row changed height.
    pub(in crate::app) fn run_timeline_disclosure_action(
        &mut self,
        session_id: Option<&VibexSessionId>,
        child_agent_session_id: Option<&VibexSessionId>,
        cx: &mut Context<Self>,
        mutate: impl FnOnce(&mut Self, &mut Context<Self>),
    ) {
        self.with_session_view_for_render(session_id, |this| {
            mutate(this, cx);
        });
        if let Some(child_session_id) = child_agent_session_id {
            if let Some(scroller) = self
                .child_agent_timeline_scrollers
                .get(child_session_id.as_str())
                .cloned()
            {
                scroller.update(cx, |state, cx| state.remeasure(cx));
            }
            self.notify_child_agent_rail(cx);
        }
        cx.notify();
    }

    /// Where a reasoning row's body reveal is, and the state its click answers.
    ///
    /// A reasoning row travels on the same spring a tool card's detail does, so
    /// the header can answer the click in the frame it lands while the body is
    /// still opening or closing. The channel is keyed by the row rather than by
    /// the click, which is what leaves an interrupted reveal to carry on from
    /// where it was instead of restarting.
    pub(in crate::app) fn reasoning_reveal(
        &mut self,
        row_id: &str,
        open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> ReasoningReveal {
        let id = format!("reasoning-body:{row_id}");
        let progress = self.timeline_disclosure_progress(&id, open, window, cx);
        // A body in flight is the shape the row is being measured as, and the
        // streaming hold would otherwise freeze the run's extent at the first
        // frame of the travel and paint the rest of it as slack under the row.
        // Releasing the hold for the frame is the same answer a click gives.
        if let Some(height) = self.timeline_process_unit_heights.get_mut(row_id) {
            height.layout_invalidated |= progress > 0.0 && progress < 1.0;
        }
        ReasoningReveal::new(id, open, progress)
    }

    /// Open or close the recorded answers under a settled elicitation row.
    ///
    /// Shares [`Self::timeline_command_expansion`] with the other timeline
    /// disclosures, so the turn's layout signature already invalidates when this
    /// row changes shape.
    pub(in crate::app) fn toggle_elicitation_expansion(
        &mut self,
        row_id: String,
        turn_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let expanded = self
            .timeline_command_expansion
            .get(&row_id)
            .copied()
            .unwrap_or(false);
        self.set_timeline_disclosure(row_id, turn_id.as_deref(), !expanded);
        cx.notify();
    }

    /// The disclosure header of an expanded reasoning row.
    ///
    /// Deliberately plain text: it is a single clipped line inside a row that
    /// is already dominated by the Markdown body, so a second Markdown surface
    /// here would double the per-row element count, keyed state and selection
    /// bookkeeping for no visible gain. The live reasoning body has no
    /// `TimelineRow` of its own and carries no search highlight, so it passes
    /// `None`.
    pub(in crate::app) fn reasoning_first_line_text(
        &self,
        row: Option<&TimelineRow>,
        source: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let text = match row {
            Some(row) => self.session_search_highlighted_row_text(row, source.to_string(), cx),
            None => StyledText::new(source.to_string()),
        };
        div()
            .min_w_0()
            .max_w_full()
            .flex_shrink(1.0)
            .truncate()
            .child(text)
            .into_any_element()
    }

    pub(in crate::app) fn reasoning_markdown_view(
        &mut self,
        id: impl Into<ElementId>,
        source: Arc<str>,
        search_highlight: Option<SessionSearchHighlight>,
        cx: &mut Context<Self>,
    ) -> TextView {
        let markdown_entity = cx.weak_entity();
        let image_plugin = self.session_image_plugin(markdown_entity.clone());
        let token_plugin = self.inline_token_markdown_plugin(
            markdown_entity.clone(),
            Arc::new(BTreeMap::new()),
            None,
            cx,
        );
        let id: ElementId = id.into();
        let state = self.markdown_text_state(
            &format!("{id}"),
            &source,
            search_highlight.as_ref(),
            false,
            cx,
        );
        session_markdown_text_view(
            &state,
            MarkdownPresentation::Thought,
            cx,
            image_plugin,
            Some(token_plugin),
            None,
            move |url, _, window, cx| {
                let _ = markdown_entity
                    .update(cx, |this, cx| this.open_markdown_link(url, "", window, cx));
            },
        )
    }

    /// Draw an expanded reasoning row: the first line beside the brain, then the
    /// rest of the thought under the connector bar.
    ///
    /// `window` holds the body to a fixed viewport when the Agent is still
    /// producing it and the reader chose [`ReasoningExpansionMode::Window`];
    /// `None` renders every row the thought has, which is what a settled
    /// thought always gets.
    ///
    /// `reveal` carries the spring the body below the first line travels on, so
    /// the row opens and closes exactly as a tool card does: the header answers
    /// the click at once, and the body takes the height the spring holds.
    // The layout carries the row's identity, its header, its body and both
    // disclosures the row answers to; they travel together because the click
    // they serve is one gesture.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn render_expanded_reasoning_layout(
        &mut self,
        row_id: String,
        turn_id: Option<String>,
        first_line: AnyElement,
        body: ReasoningBody,
        reveal: ReasoningReveal,
        body_reveal: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tooltip = if reveal.open {
            self.strings().agent_collapse_process
        } else {
            self.strings().agent_expand_process
        };
        let open = reveal.open;
        let toggle_id = row_id.clone();
        let header_id = format!("reasoning-header:{row_id}");
        let header_debug_selector = header_id.clone();
        let (click_session_id, click_child_session_id) = self.disclosure_click_session_target();
        // Scope the collapse click target, pointer cursor, and tooltip strictly
        // to the header row (`first_line_row`: brain icon + first line + chevron)
        // rather than the entire expanded layout so drag-selecting text inside
        // the Markdown body never collapses the thought on mouse-up.
        let layout = render_reasoning_first_line_layout_with_header(
            cx.theme().muted_foreground,
            first_line,
            body.remaining,
            body.window,
            reveal,
            body_reveal,
            move |header_row| {
                header_row
                    .id(header_id)
                    .debug_selector(move || header_debug_selector.clone())
                    .cursor_pointer()
                    .tooltip(move |window, cx| Tooltip::new(tooltip).build(window, cx))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        // Pressing the disclosure header toggles expansion rather
                        // than anchoring a window-level text selection across the
                        // reasoning body.
                        gpui_base::GlobalState::suppress_text_selection(cx);
                        cx.stop_propagation();
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        // The click answers the state the reader asked for, not the spring:
                        // a body still travelling back reopens instead of ignoring it.
                        this.run_timeline_disclosure_action(
                            click_session_id.as_ref(),
                            click_child_session_id.as_ref(),
                            cx,
                            |this, cx| {
                                this.toggle_reasoning_expansion(
                                    toggle_id.clone(),
                                    turn_id.clone(),
                                    open,
                                    cx,
                                );
                            },
                        );
                    }))
                    .into_any_element()
            },
        );
        layout.id(row_id).into_any_element()
    }

    /// The height a live reasoning body is held to, or `None` while the reader's
    /// expansion mode asks for the whole thought.
    ///
    /// Only a body that is still arriving is windowed: the window exists to keep
    /// a growing thought from rewriting the timeline under the reader's hand,
    /// and a thought the Agent has finished with is not growing any more. The
    /// same six rows the TUI keeps are measured from the body that goes *into*
    /// the window — everything after the first line, which is drawn beside the
    /// brain rather than inside the box.
    pub(in crate::app) fn reasoning_window(
        &self,
        streaming: bool,
        remaining: Option<&str>,
    ) -> Option<f32> {
        if !self.live_reasoning_uses_window(streaming) {
            return None;
        }
        Some(reasoning_window_height(
            remaining.unwrap_or_default(),
            self.estimated_timeline_chars_per_line(),
        ))
    }

    pub(in crate::app) fn render_live_reasoning(
        &mut self,
        turn: &TimelineConversationTurn,
        body: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let row_id = format!("reasoning-live:{}", turn.id);
        let expanded = self.reasoning_row_open(&row_id);
        let reveal = self.reasoning_reveal(&row_id, expanded, window, cx);
        let tooltip = self.strings().agent_expand_process;
        let turn_id = turn.id.clone();
        if expanded || reveal.draws_body() {
            let (source, _) = self.timeline_live_reasoning_source(&turn_id, body);
            let (first_line_source, remaining_source) = reasoning_source_parts(source.as_ref());
            let first_line = self.reasoning_first_line_text(None, first_line_source, cx);
            // This body has no `TimelineRow` of its own, but it is the live
            // reasoning of the turn by construction — the caller only reaches it
            // while the turn is unfinished — so the window applies to it exactly
            // as it does to a streaming row.
            let live_window = self.live_reasoning_uses_window(true);
            let remaining_source = remaining_source.map(|source| {
                if live_window {
                    vibex_ui::timeline::reasoning_window_tail(source)
                } else {
                    source
                }
            });
            let window = self.reasoning_window(true, remaining_source);
            let surface_id = if live_window {
                format!("thought:{row_id}:window")
            } else {
                format!("thought:{row_id}:remaining")
            };
            let remaining = remaining_source.map(|source| {
                self.reasoning_markdown_view(surface_id, Arc::<str>::from(source), None, cx)
                    .w_full()
                    .min_w_0()
                    .text_color(cx.theme().muted_foreground)
                    .into_any_element()
            });
            return self.render_expanded_reasoning_layout(
                row_id,
                Some(turn_id),
                first_line,
                ReasoningBody { remaining, window },
                reveal,
                None,
                cx,
            );
        }
        let sequence = i64::try_from(self.active_timeline().revision).unwrap_or(i64::MAX);
        let summary = timeline_reasoning_summary_cached_at(
            &mut self.timeline_reasoning_summaries,
            row_id.clone(),
            sequence,
            body,
            true,
            Instant::now(),
        );
        let live = self.borrowed_session_turn_is_live();
        let content = render_agent_thinking_indicator(
            &row_id,
            &summary.preview,
            None,
            live,
            self.live_label_frame_gate.animating(),
            cx,
        );
        let toggle_id = row_id.clone();
        let row_debug_selector = row_id.clone();
        let mut container = h_flex()
            .id(row_id.clone())
            .debug_selector(move || row_debug_selector.clone())
            .w_full()
            .min_w_0()
            .items_center()
            .gap_1()
            .child(content);
        if summary.has_more {
            let (click_session_id, click_child_session_id) = self.disclosure_click_session_target();
            container = container
                .cursor_pointer()
                .tooltip(move |window, cx| Tooltip::new(tooltip).build(window, cx))
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    gpui_base::GlobalState::suppress_text_selection(cx);
                    cx.stop_propagation();
                })
                .child(Icon::new(IconName::ChevronRight).size(px(14.0)).flex_none())
                .on_click(cx.listener(move |this, _, _, cx| {
                    // The preview is the closed shape, so the click opens it.
                    this.run_timeline_disclosure_action(
                        click_session_id.as_ref(),
                        click_child_session_id.as_ref(),
                        cx,
                        |this, cx| {
                            this.toggle_reasoning_expansion(
                                toggle_id.clone(),
                                Some(turn_id.clone()),
                                false,
                                cx,
                            );
                        },
                    );
                }));
        }
        container.into_any_element()
    }

    pub(in crate::app) fn render_reasoning_row(
        &mut self,
        row: &TimelineRow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if row.body.trim().is_empty() {
            return div().id(row.id.clone()).into_any_element();
        }
        let row_id = row.id.clone();
        let turn_id = row.turn_id.clone();
        let expanded = self.reasoning_row_open(&row_id);
        let reveal = self.reasoning_reveal(&row_id, expanded, window, cx);
        // A body still travelling back keeps the expanded shape on screen, the
        // same way a closing tool card keeps its detail until the spring lands.
        if expanded || reveal.draws_body() {
            let search_highlight =
                self.session_search_highlight_for_rows(std::slice::from_ref(row));
            let (markdown_source, _) = self.timeline_markdown_source(row);
            let (first_line_source, remaining_source) = reasoning_source_parts(&markdown_source);
            // A long settled thought is drawn as its head until the reader asks
            // for the rest, so an opened row does not lay the whole thought out
            // on every frame it is on screen.
            let body_revealed = self.reasoning_body_revealed(row);
            let (remaining_source, hidden_body_bytes) =
                self.reasoning_row_body_source(row, remaining_source);
            // The same viewport a settled message body gets: a long thought is
            // read through a chunk table that lays out the chunks it shows. A
            // thought still arriving keeps one surface; the live window decides
            // its shape.
            let body_windowed = !self.row_is_arriving(row)
                && self.timeline_body_windowed(remaining_source.as_deref().unwrap_or_default());
            let windowed_body = body_windowed.then(|| {
                let body = remaining_source
                    .clone()
                    .unwrap_or_else(|| Arc::<str>::from(""));
                self.render_windowed_body(row, body, search_highlight.clone(), cx)
            });
            let body_reveal_control = (hidden_body_bytes > 0
                || (body_revealed && self.row_body_folds(row)))
            .then(|| self.timeline_body_reveal_control(row, hidden_body_bytes, cx));
            // The disclosure header is one short, muted line. Rendering it as a
            // second `MarkdownView` bought nothing but a second element tree,
            // keyed state entry, selection buffer and hitbox per reasoning row;
            // a long turn expands hundreds of rows per frame, so the header
            // stays plain text and only the body keeps the Markdown surface.
            let first_line = self.reasoning_first_line_text(Some(row), first_line_source, cx);
            let arriving = self.row_is_arriving(row);
            let live_window = self.live_reasoning_uses_window(arriving);
            let remaining_source = remaining_source.map(|source| {
                if live_window {
                    reasoning_window_source(&source)
                } else {
                    source
                }
            });
            let window = self.reasoning_window(arriving, remaining_source.as_deref());
            let surface_id = if live_window {
                format!("thought:{}:window", row.id)
            } else {
                format!("thought:{}:remaining", row.id)
            };
            let remaining = match windowed_body {
                Some(body) => Some(body),
                None => remaining_source.map(|source| {
                    self.reasoning_markdown_view(surface_id, source, search_highlight, cx)
                        .w_full()
                        .min_w_0()
                        .text_color(cx.theme().muted_foreground)
                        .into_any_element()
                }),
            };
            return self.render_expanded_reasoning_layout(
                row_id,
                turn_id,
                first_line,
                ReasoningBody { remaining, window },
                reveal,
                body_reveal_control,
                cx,
            );
        }
        let summary = timeline_reasoning_summary_cached_at(
            &mut self.timeline_reasoning_summaries,
            row_id.clone(),
            row.last_sequence,
            &row.body,
            row.streaming,
            Instant::now(),
        );
        let disclosure_visible = summary.has_more;
        let content = if row.streaming {
            let live = self.borrowed_session_turn_is_live();
            render_agent_thinking_indicator(
                &row_id,
                &summary.preview,
                None,
                live,
                self.live_label_frame_gate.animating(),
                cx,
            )
        } else {
            div()
                .id(format!("reasoning-preview:{row_id}"))
                .min_w_0()
                .truncate()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(summary.preview.to_string())
                .into_any_element()
        };
        let tooltip = self.strings().agent_expand_process;
        let toggle_id = row_id.clone();
        let toggle_turn_id = turn_id.clone();
        let row_selector = format!("reasoning-row:{row_id}");
        let row_debug_selector = row_selector.clone();
        // Keep the disclosure chevron beside the text content instead of
        // pushing it to the far edge of the row. The content is shrinkable, so
        // long previews still truncate before the chevron.
        let mut container = h_flex()
            .id(row_selector)
            .debug_selector(move || row_debug_selector.clone())
            .w_full()
            .min_w_0()
            .items_center()
            .gap_1()
            .text_color(cx.theme().muted_foreground)
            .child(content);
        if disclosure_visible {
            let (click_session_id, click_child_session_id) = self.disclosure_click_session_target();
            container = container
                .cursor_pointer()
                .tooltip(move |window, cx| Tooltip::new(tooltip).build(window, cx))
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    gpui_base::GlobalState::suppress_text_selection(cx);
                    cx.stop_propagation();
                })
                .child(Icon::new(IconName::ChevronRight).size(px(14.0)).flex_none())
                .on_click(cx.listener(move |this, _, _, cx| {
                    // The preview is the closed shape, so the click opens it.
                    this.run_timeline_disclosure_action(
                        click_session_id.as_ref(),
                        click_child_session_id.as_ref(),
                        cx,
                        |this, cx| {
                            this.toggle_reasoning_expansion(
                                toggle_id.clone(),
                                toggle_turn_id.clone(),
                                false,
                                cx,
                            );
                        },
                    );
                }));
        }
        container.into_any_element()
    }

    pub(in crate::app) fn render_thought_process_row(
        &mut self,
        row: &TimelineRow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if row.kind == TimelineRowKind::Reasoning {
            return self.render_reasoning_row(row, window, cx);
        }
        // Plans retain the compact muted markdown presentation used by the
        // existing process timeline.
        if row.body.is_empty() {
            return div().id(row.id.clone()).into_any_element();
        }
        let search_highlight = self.session_search_highlight_for_rows(std::slice::from_ref(row));
        let (markdown_source, _) = self.timeline_markdown_source(row);
        let markdown_entity = cx.weak_entity();
        let image_plugin = self.session_image_plugin(markdown_entity.clone());
        let token_plugin = self.inline_token_markdown_plugin(
            markdown_entity.clone(),
            Arc::new(BTreeMap::new()),
            None,
            cx,
        );
        let markdown_state = self.markdown_text_state(
            &format!("thought:{}", row.id),
            &markdown_source,
            search_highlight.as_ref(),
            row.streaming,
            cx,
        );
        let markdown_view = session_markdown_text_view(
            &markdown_state,
            MarkdownPresentation::Thought,
            cx,
            image_plugin,
            Some(token_plugin),
            None,
            move |url, _, window, cx| {
                let _ = markdown_entity
                    .update(cx, |this, cx| this.open_markdown_link(url, "", window, cx));
            },
        );
        div()
            .id(row.id.clone())
            .w_full()
            .min_w_0()
            .text_color(cx.theme().muted_foreground)
            .child(markdown_view)
            .into_any_element()
    }

    pub(in crate::app) fn render_plan_activity(
        &mut self,
        row: &TimelineRow,
        turn_live: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.timeline_row_latest_item(row).is_some_and(|item| {
            matches!(
                item.payload,
                TimelinePayload::Plan(_) | TimelinePayload::TodoUpdate(_)
            )
        }) {
            self.render_process_activity_entry(row, None, turn_live, window, cx)
        } else {
            self.render_thought_process_row(row, window, cx)
        }
    }

    pub(in crate::app) fn activity_turn_is_live(&self, turn: &TimelineConversationTurn) -> bool {
        if timeline_turn_finished(turn) {
            return false;
        }
        if let Some(session_id) = self.child_agent_render_session.as_ref() {
            return self
                .child_agent_timelines
                .get(session_id.as_str())
                .and_then(|state| state.session.as_ref())
                .is_some_and(|session| agent_turn_is_active(false, Some(session.state)));
        }
        self.borrowed_session_turn_is_live()
    }

    pub(in crate::app) fn render_process_activity_group(
        &mut self,
        turn: &TimelineConversationTurn,
        group: &TimelineProcessActivityGroup,
        rows: &[TimelineRow],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let turn_live = self.activity_turn_is_live(turn);
        let expanded = timeline_activity::group_open(
            turn,
            group,
            self.timeline_command_expansion.get(&group.id).copied(),
            self.ui_state.session.auto_collapse_tool_calls,
        );
        let progress = self.timeline_disclosure_progress(&group.id, expanded, window, cx);
        let group_id = group.id.clone();
        let turn_id = turn.id.clone();
        let (click_session_id, click_child_session_id) = self.disclosure_click_session_target();
        let mut summary = timeline_activity::ActivitySummary::default();
        for row in rows {
            let activity = self.activity_projection_cached(row);
            summary.record(&activity, &row.id);
        }
        let header = timeline_activity::summary_header(
            format!("activity-summary:{}", group.id),
            summary.label(timeline_activity::current_locale()),
            expanded,
            progress,
            rows.iter()
                .any(|row| timeline_activity::is_running(row, turn_live)),
            self.live_label_frame_gate.animating(),
            cx,
        )
        .tooltip(if expanded {
            self.strings().agent_collapse_process
        } else {
            self.strings().agent_expand_process
        })
        .on_click(cx.listener(move |this, _, _, cx| {
            this.run_timeline_disclosure_action(
                click_session_id.as_ref(),
                click_child_session_id.as_ref(),
                cx,
                |this, _| {
                    this.set_timeline_disclosure(group_id.clone(), Some(&turn_id), !expanded);
                },
            );
        }));
        let summary_selector = format!("activity-summary:{}", group.id);
        let group_selector = format!("activity-group:{}", group.id);
        let mut body = v_flex()
            .id(group.id.clone())
            .debug_selector(move || group_selector.clone())
            .w_full()
            .min_w_0()
            .flex_none()
            .child(
                div()
                    .debug_selector(move || summary_selector.clone())
                    .child(header),
            );
        if progress > 0.0 {
            // A pending reveal points at one row of the group and scrolls to
            // it, and the spike's window has no pin: while one is pending the
            // body stays inline so the row it names still exists. The real
            // element pins the row instead, the way [`TimelineProcessRun`] pins
            // a unit.
            let pending_reveal = self.pending_permission_reveal_item_id.is_some()
                || self.pending_session_search_reveal_item_id.is_some();
            let rows_element = if timeline_group_body_windowing()
                && !pending_reveal
                && self.timeline_group_rows_exceed_flow_budget(rows)
            {
                // SPIKE: build only the rows the viewport shows. See
                // [`timeline_group_body`] for what the real element still owes.
                self.windowed_group_body(turn, group, rows, turn_live, window, cx)
            } else {
                let children = rows
                    .iter()
                    .enumerate()
                    .map(|(index, row)| {
                        #[cfg(test)]
                        self.timeline_group_rows_built.push(index);
                        self.render_group_body_row(row, index, rows.len(), turn_live, window, cx)
                    })
                    .collect::<Vec<_>>();
                v_flex()
                    .w_full()
                    .min_w_0()
                    .flex_none()
                    .children(children)
                    .into_any_element()
            };
            body = body.child(timeline_disclosure_body(
                format!("activity-body:{}", group.id),
                progress,
                // The box every row of the body is laid out inside, whether the
                // body windows them or not. The regression that clipped a
                // windowed group's newest rows is a row painted below this box,
                // so the test reads it by the group's own selector.
                v_flex()
                    .w_full()
                    .min_w_0()
                    .flex_none()
                    .py_0p5()
                    .debug_selector({
                        let selector = format!("activity-group-body:{}", group.id);
                        move || selector.clone()
                    })
                    .child(rows_element)
                    .into_any_element(),
            ));
        }
        body.into_any_element()
    }

    /// One row of an expanded process group's body, as both bodies paint it.
    pub(in crate::app) fn render_group_body_row(
        &mut self,
        row: &TimelineRow,
        index: usize,
        row_count: usize,
        turn_live: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let continues = Some(index + 1 < row_count);
        if row.kind == TimelineRowKind::FileOperation
            && self.ui_state.session.enhanced_file_operation_display
        {
            self.render_file_operation_entry(row, continues, turn_live, window, cx)
        } else {
            self.render_process_activity_entry(row, continues, turn_live, window, cx)
        }
    }

    /// The windowed body of a long, expanded process group.
    ///
    /// SPIKE. The rows are built during the body's own prepaint — after this
    /// render has returned, exactly like [`TimelineProcessRun`]'s units — so the
    /// builder re-enters the workbench to reach each row's current state, and
    /// the recorder feeds the heights it measured back into the row table.
    pub(in crate::app) fn windowed_group_body(
        &mut self,
        turn: &TimelineConversationTurn,
        group: &TimelineProcessActivityGroup,
        rows: &[TimelineRow],
        turn_live: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (origins, total_height) = self.timeline_group_row_origins(rows);
        let entity = cx.weak_entity();
        let session_id = self.timeline.session_id.clone();
        let turn_id = turn.id.clone();
        let group_id = group.id.clone();

        let build_entity = entity.clone();
        let build_session = session_id.clone();
        let build_turn = turn_id.clone();
        let build_group = group_id.clone();
        let build_row = Box::new(move |index: usize, window: &mut Window, cx: &mut App| {
            build_entity
                .update(cx, |this, cx| {
                    this.with_session_view_for_render(build_session.as_ref(), |this| {
                        let Some(turn) = this.timeline_turn_by_id(&build_turn) else {
                            return Empty.into_any_element();
                        };
                        let enhanced = this.ui_state.session.enhanced_command_execution_display;
                        let Some(rows) = timeline_group_body_rows(&turn, &build_group, enhanced)
                        else {
                            return Empty.into_any_element();
                        };
                        let Some(row) = rows.get(index) else {
                            return Empty.into_any_element();
                        };
                        #[cfg(test)]
                        this.timeline_group_rows_built.push(index);
                        this.render_group_body_row(row, index, rows.len(), turn_live, window, cx)
                    })
                })
                .unwrap_or_else(|_| Empty.into_any_element())
        });

        let record_entity = entity;
        let record_session = session_id;
        let record_turn = turn_id;
        let record_group = group_id;
        let record_row_count = rows.len();
        let expected_expanded: Rc<Vec<bool>> = Rc::new(
            rows.iter()
                .map(|row| self.timeline_group_row_expanded(row))
                .collect(),
        );
        let record = Box::new(move |measurements: &[(usize, f32)], cx: &mut App| {
            let Some(entity) = record_entity.upgrade() else {
                return;
            };
            let already_settled = {
                let this = entity.read(cx);
                let view = match record_session.as_ref() {
                    Some(sid) if this.timeline.session_id.as_ref() != Some(sid) => {
                        this.session_views.get(sid.as_str())
                    }
                    _ => Some(&this.view),
                };
                view.is_some_and(|view| {
                    let width = view.timeline_layout_width;
                    let Some(turn) = view
                        .conversation_turns_render_cache
                        .borrow()
                        .iter()
                        .find(|turn| turn.id == record_turn)
                        .cloned()
                        .or_else(|| {
                            view.conversation_turns_cache
                                .iter()
                                .find(|turn| turn.id == record_turn)
                                .cloned()
                        })
                    else {
                        return true;
                    };
                    let enhanced = this.ui_state.session.enhanced_command_execution_display;
                    let Some(rows) = timeline_group_body_rows(&turn, &record_group, enhanced)
                    else {
                        return true;
                    };
                    if rows.len() != record_row_count {
                        return true;
                    }
                    measurements.iter().all(|&(index, measured)| {
                        let Some(row) = rows.get(index) else {
                            return true;
                        };
                        if !measured.is_finite() || measured <= 0.0 {
                            return true;
                        }
                        let measured = measured.ceil().max(1.0);
                        let Some(&expanded) = expected_expanded.get(index) else {
                            return false;
                        };
                        let Some(current) = view.timeline_group_row_heights.get(&row.id) else {
                            return false;
                        };
                        let height = if row.streaming {
                            current.height.max(measured)
                        } else {
                            measured
                        };
                        current.last_sequence == row.last_sequence
                            && current.expanded == expanded
                            && same_timeline_layout_width(current.layout_width, width)
                            && (current.height - height).abs() < 1.0
                    })
                })
            };
            if already_settled {
                return;
            }
            entity.update(cx, |this, cx| {
                // Prepaint runs after the whole tree is built, so the borrowed
                // view may already belong to another pane. The measurement
                // belongs to the session whose rows were laid out, exactly as
                // the builder routes above and the unit run's recorder does:
                // writing it into the focused pane's table leaves this pane
                // placing its rows from estimates for every frame.
                this.with_session_view_for_render(record_session.as_ref(), |this| {
                    let Some(turn) = this.timeline_turn_by_id(&record_turn) else {
                        return;
                    };
                    let enhanced = this.ui_state.session.enhanced_command_execution_display;
                    let Some(rows) = timeline_group_body_rows(&turn, &record_group, enhanced)
                    else {
                        return;
                    };
                    // A projection that changed shape under the frame belongs to
                    // the next one; its indices no longer address these
                    // measurements.
                    if rows.len() != record_row_count {
                        return;
                    }
                    this.record_timeline_group_row_heights(rows, measurements, cx);
                });
            });
        });

        timeline_group_body::timeline_group_body(
            origins,
            total_height,
            timeline_group_row_overscan(),
            self.timeline_rows_hang_from_bottom(),
            build_row,
            record,
        )
    }

    /// The turn projection a body built during prepaint belongs to.
    ///
    /// The body is built after the frame's render has returned, so it resolves
    /// the turn from the frame's own projection rather than holding the whole
    /// turn alive for as long as the element is mounted.
    pub(in crate::app) fn timeline_turn_by_id(
        &self,
        turn_id: &str,
    ) -> Option<Rc<TimelineConversationTurn>> {
        if let Some(turn) = self
            .conversation_turns_render_cache
            .borrow()
            .iter()
            .find(|turn| turn.id == turn_id)
            .cloned()
        {
            return Some(turn);
        }
        self.conversation_turns_cache
            .iter()
            .find(|turn| turn.id == turn_id)
            .cloned()
    }

    pub(in crate::app) fn timeline_group_row_expanded(&mut self, row: &TimelineRow) -> bool {
        if matches!(
            row.kind,
            TimelineRowKind::FileOperation | TimelineRowKind::ToolCall
        ) {
            let activity = self.activity_projection_cached(row);
            if self.timeline_viewed_image_path(row, &activity).is_some() {
                return self
                    .timeline_command_expansion
                    .get(&row.id)
                    .copied()
                    .unwrap_or(true);
            }
        }
        self.timeline_command_expansion
            .get(&row.id)
            .copied()
            .unwrap_or(false)
    }

    pub(in crate::app) fn timeline_process_units_exceed_flow_budget(
        &self,
        units: &[TimelineProcessUnit],
    ) -> bool {
        if units.len() > TIMELINE_PROCESS_RUN_FLOW_LIMIT {
            return true;
        }
        if units.len() <= 1 {
            return false;
        }
        let mut total_height = 0.0_f32;
        for (index, unit) in units.iter().enumerate() {
            let height = cached_timeline_process_unit_height(
                self.timeline_process_unit_heights.get(&unit.id),
                unit.revision,
                unit.streaming,
            )
            .unwrap_or(unit.estimated_height);
            total_height += height.max(1.0);
            if index > 0 {
                total_height += TIMELINE_PROCESS_UNIT_GAP;
            }
            if total_height > TIMELINE_PROCESS_RUN_FLOW_MAX_HEIGHT_PX {
                return true;
            }
        }
        false
    }

    pub(in crate::app) fn timeline_group_rows_exceed_flow_budget(
        &mut self,
        rows: &[TimelineRow],
    ) -> bool {
        if rows.len() > TIMELINE_GROUP_ROW_WINDOW_MIN_ROWS {
            return true;
        }
        if rows.len() <= 2 {
            return false;
        }
        let width = self.timeline_layout_width;
        let mut total_height = 0.0_f32;
        for row in rows {
            total_height += self.timeline_group_row_height(row, width).max(1.0);
            if total_height > TIMELINE_PROCESS_RUN_FLOW_MAX_HEIGHT_PX {
                return true;
            }
        }
        false
    }

    pub(in crate::app) fn timeline_turn_uses_windowed_process_rows(
        &mut self,
        turn: &TimelineConversationTurn,
    ) -> bool {
        if turn.process_rows.len() > TIMELINE_PROCESS_RUN_FLOW_LIMIT {
            return true;
        }
        let units = self.timeline_process_units(turn);
        if self.timeline_process_units_exceed_flow_budget(&units) {
            return true;
        }
        if !timeline_group_body_windowing() {
            return false;
        }
        for unit in units.iter() {
            if let TimelineProcessUnitKind::Group(group) = &unit.kind
                && timeline_activity::group_open(
                    turn,
                    group,
                    self.timeline_command_expansion.get(&group.id).copied(),
                    self.ui_state.session.auto_collapse_tool_calls,
                )
                && let Some(rows) = turn.process_rows.get(group.start_row..group.end_row)
                && self.timeline_group_rows_exceed_flow_budget(rows)
            {
                return true;
            }
        }
        false
    }

    /// The height one row of an expanded group is placed at this frame.
    ///
    /// A measurement beats the estimator, and the estimate stands until the row
    /// has been laid out once. A streamed row never shrinks inside one content
    /// box: incomplete Markdown lays out shorter between parses, and the body
    /// reserves the total, so following a dip would pull every row below it up
    /// and the outer list with them.
    pub(in crate::app) fn timeline_group_row_height(
        &mut self,
        row: &TimelineRow,
        width: Option<f32>,
    ) -> f32 {
        let expanded = self.timeline_group_row_expanded(row);
        if let Some(current) = self.timeline_group_row_heights.get(&row.id)
            && current.last_sequence == row.last_sequence
            && current.expanded == expanded
            && same_timeline_layout_width(current.layout_width, width)
        {
            return current.height;
        }
        let estimate = self.estimated_timeline_row_height_projected(row, false);
        let height = match self.timeline_group_row_heights.get(&row.id) {
            Some(current) if row.streaming => estimate.max(current.height),
            _ => estimate,
        };
        self.timeline_group_row_heights.insert(
            row.id.clone(),
            TimelineGroupRowHeight {
                last_sequence: row.last_sequence,
                expanded,
                layout_width: width,
                height,
            },
        );
        height
    }

    /// The origin of every row of an expanded group, and the height they take.
    pub(in crate::app) fn timeline_group_row_origins(
        &mut self,
        rows: &[TimelineRow],
    ) -> (Rc<Vec<Pixels>>, Pixels) {
        let width = self.timeline_layout_width;
        let mut origins = Vec::with_capacity(rows.len());
        let mut origin = px(0.0);
        for row in rows {
            origins.push(origin);
            origin += px(self.timeline_group_row_height(row, width).max(1.0));
        }
        (Rc::new(origins), origin)
    }

    /// Records what the windowed body measured, so the rows it did not build
    /// this frame keep a real height instead of an estimate.
    pub(in crate::app) fn record_timeline_group_row_heights(
        &mut self,
        rows: &[TimelineRow],
        measurements: &[(usize, f32)],
        cx: &mut Context<Self>,
    ) {
        let width = self.timeline_layout_width;
        let mut changed = false;
        for (index, measured) in measurements {
            let Some(row) = rows.get(*index) else {
                continue;
            };
            if !measured.is_finite() || *measured <= 0.0 {
                continue;
            }
            let measured = measured.ceil().max(1.0);
            let expanded = self.timeline_group_row_expanded(row);
            let current = self.timeline_group_row_heights.get(&row.id).copied();
            let height = match current {
                Some(current) if row.streaming => current.height.max(measured),
                _ => measured,
            };
            let moved = current.is_none_or(|current| (current.height - height).abs() >= 1.0);
            self.timeline_group_row_heights.insert(
                row.id.clone(),
                TimelineGroupRowHeight {
                    last_sequence: row.last_sequence,
                    expanded,
                    layout_width: width,
                    height,
                },
            );
            changed |= moved;
        }
        if changed {
            cx.notify();
        }
    }

    /// Cached header dimensions for a timeline viewed image, read once per path.
    pub(in crate::app) fn timeline_image_intrinsic_size(
        &mut self,
        path: &Path,
    ) -> Option<(u32, u32)> {
        if let Some(size) = self.timeline_image_dimensions.get(path) {
            return *size;
        }
        let size = session_images::intrinsic_image_size(path);
        if self.timeline_image_dimensions.len() >= 256 {
            self.timeline_image_dimensions.clear();
        }
        self.timeline_image_dimensions
            .insert(path.to_path_buf(), size);
        size
    }

    pub(in crate::app) fn cached_timeline_image_intrinsic_size(
        &self,
        path: &Path,
    ) -> Option<(u32, u32)> {
        self.timeline_image_dimensions.get(path).copied().flatten()
    }

    /// The local picture an image-read activity points at, if any.
    pub(in crate::app) fn timeline_viewed_image_path(
        &self,
        row: &TimelineRow,
        activity: &timeline_activity::Activity,
    ) -> Option<PathBuf> {
        if row.failed {
            return None;
        }
        let payload = self.timeline_row_latest_item(row).map(|item| &item.payload);
        let workspace_root = self
            .view_session()
            .map(|session| session.workspace_root.as_str());
        timeline_image::image_read_path_for_payload(activity, payload, workspace_root)
    }

    pub(in crate::app) fn render_process_activity_line(
        &mut self,
        row: &TimelineRow,
        turn_live: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.render_process_activity_entry(row, None, turn_live, window, cx)
    }

    pub(in crate::app) fn timeline_viewed_image_path_for_row(
        &self,
        row: &TimelineRow,
        payload: Option<&TimelinePayload>,
    ) -> Option<PathBuf> {
        if row.failed {
            return None;
        }
        let locale = locale::current_locale();
        let workspace_root = self
            .view_session()
            .map(|session| session.workspace_root.as_str());
        if let Some((sequence, cached)) = self.timeline_activity_projections.get(&row.id)
            && *sequence == row.last_sequence
            && cached.locale == locale
        {
            return timeline_image::image_read_path_for_payload(
                &cached.activity,
                payload,
                workspace_root,
            );
        }
        let activity = timeline_activity::project(row, payload);
        timeline_image::image_read_path_for_payload(&activity, payload, workspace_root)
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn render_viewed_image_activity_entry(
        &mut self,
        row: &TimelineRow,
        activity: &timeline_activity::Activity,
        image_path: &Path,
        continues: Option<bool>,
        turn_live: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let expanded = self
            .timeline_command_expansion
            .get(&row.id)
            .copied()
            .unwrap_or(true);
        let progress = self.timeline_disclosure_progress(&row.id, expanded, window, cx);
        let running = timeline_activity::is_running(row, turn_live);
        let label = timeline_image::viewed_image_label(1, running);
        let target_name = timeline_activity::target(activity);
        let accessibility_label = if target_name.trim().is_empty() {
            label.clone()
        } else {
            format!("{label} ({target_name})")
        };
        let highlighted_target = self
            .session_search_highlight_for_rows(std::slice::from_ref(row))
            .map(|highlight| {
                session_search_highlighted_text(
                    target_name.to_string(),
                    &highlight.query,
                    session_search_keyword_highlight(highlight.active, cx),
                )
                .into_any_element()
            });
        let toggle_id = row.id.clone();
        let turn_id = row.turn_id.clone();
        let (click_session_id, click_child_session_id) = self.disclosure_click_session_target();
        let header = timeline_activity::viewed_image_header(
            format!("activity:{}", row.id),
            label,
            accessibility_label,
            running,
            expanded,
            progress,
            highlighted_target,
            self.live_label_frame_gate.animating(),
            cx,
        )
        .tab_stop(true)
        .on_click(cx.listener(move |this, _, _, cx| {
            this.run_timeline_disclosure_action(
                click_session_id.as_ref(),
                click_child_session_id.as_ref(),
                cx,
                |this, _| {
                    this.set_timeline_disclosure(toggle_id.clone(), turn_id.as_deref(), !expanded);
                },
            );
        }));
        let detail = if progress > 0.0 {
            let rem_size = f32::from(window.rem_size());
            let available_width =
                (self.estimated_timeline_content_width() - 2.0 * rem_size).max(0.0);
            let workspace_root = self
                .view_session()
                .map(|session| session.workspace_root.as_str());
            let reveal_path =
                agent_file_operation_preview_path(&image_path.to_string_lossy(), workspace_root);
            let resolved_local_path = if self.remote_client.is_some() {
                if let (Some(session), Some(rel)) = (self.view_session(), reveal_path.as_deref()) {
                    self.resolve_or_fetch_remote_workspace_image(&session.workspace_id, rel)
                } else {
                    None
                }
            } else {
                Some(image_path.to_path_buf())
            };
            let display_path = resolved_local_path.as_deref().unwrap_or(image_path);
            let intrinsic_size = self.timeline_image_intrinsic_size(display_path);
            let card = timeline_image::preview_card(
                &row.id,
                display_path,
                target_name,
                intrinsic_size,
                available_width,
                rem_size,
                reveal_path,
                cx.weak_entity(),
                cx,
            );
            Some(timeline_disclosure_body(
                format!("activity-detail:{}", row.id),
                progress,
                div()
                    .w_full()
                    .min_w_0()
                    .pb_2()
                    .child(card)
                    .into_any_element(),
            ))
        } else {
            None
        };
        timeline_activity::row_with_detail_rail(
            &row.id,
            ProcessActivityIcon::Image,
            false,
            continues,
            detail.is_some().then_some(progress),
            header.into_any_element(),
            detail,
            cx,
        )
    }

    /// The phone frame a row carries, if it is a `phone_observe`/`phone_act`
    /// result whose picture still exists on disk.
    pub(in crate::app) fn timeline_phone_frame(
        &self,
        row: &TimelineRow,
    ) -> Option<timeline_phone::PhoneFrame> {
        if row.failed {
            return None;
        }
        let item = self.timeline_row_latest_item(row)?;
        let vibex_core::TimelinePayload::ToolCall(tool) = &item.payload else {
            return None;
        };
        timeline_phone::frame_for_tool(tool).filter(timeline_phone::PhoneFrame::is_readable)
    }

    pub(in crate::app) fn render_phone_frame_entry(
        &mut self,
        row: &TimelineRow,
        frame: &timeline_phone::PhoneFrame,
        continues: Option<bool>,
        turn_live: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let projection = self.tool_card_projection_cached(row);
        let label = timeline_phone::gesture_label(frame);
        let running = timeline_activity::is_running(row, turn_live);
        let expanded = self
            .timeline_command_expansion
            .get(&row.id)
            .copied()
            .unwrap_or(true);
        let progress = self.timeline_disclosure_progress(&row.id, expanded, window, cx);
        let toggle_id = row.id.clone();
        let turn_id = row.turn_id.clone();
        let (click_session_id, click_child_session_id) = self.disclosure_click_session_target();
        let target = timeline_activity::target(&projection.activity).to_string();
        let accessibility_label = if target.trim().is_empty() {
            label.clone()
        } else {
            format!("{label} ({target})")
        };
        let header = timeline_activity::header(
            format!("activity:{}", row.id),
            &projection.activity,
            running,
            Some((expanded, progress)),
            Some(
                div()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .child(accessibility_label)
                    .into_any_element(),
            ),
            None,
            self.live_label_frame_gate.animating(),
            cx,
        )
        .tab_stop(true)
        .on_click(cx.listener(move |this, _, _, cx| {
            this.run_timeline_disclosure_action(
                click_session_id.as_ref(),
                click_child_session_id.as_ref(),
                cx,
                |this, _| {
                    this.set_timeline_disclosure(toggle_id.clone(), turn_id.as_deref(), !expanded);
                },
            );
        }));
        let detail = if progress > 0.0 {
            let rem_size = f32::from(window.rem_size());
            let available_width =
                (self.estimated_timeline_content_width() - 2.0 * rem_size).max(0.0);
            let card = timeline_phone::frame_card(
                &row.id,
                frame,
                available_width,
                rem_size,
                cx.weak_entity(),
                cx,
            );
            Some(timeline_disclosure_body(
                format!("activity-detail:{}", row.id),
                progress,
                div()
                    .w_full()
                    .min_w_0()
                    .pb_2()
                    .child(card)
                    .into_any_element(),
            ))
        } else {
            None
        };
        timeline_activity::row_with_detail_rail(
            &row.id,
            ProcessActivityIcon::Generic,
            row.failed,
            continues,
            detail.is_some().then_some(progress),
            header.into_any_element(),
            detail,
            cx,
        )
    }

    pub(in crate::app) fn render_process_activity_entry(
        &mut self,
        row: &TimelineRow,
        continues: Option<bool>,
        turn_live: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let projection = self.tool_card_projection_cached(row);
        if let Some(frame) = self.timeline_phone_frame(row) {
            return self.render_phone_frame_entry(row, &frame, continues, turn_live, window, cx);
        }
        if let Some(image_path) = self.timeline_viewed_image_path(row, &projection.activity) {
            return self.render_viewed_image_activity_entry(
                row,
                &projection.activity,
                &image_path,
                continues,
                turn_live,
                window,
                cx,
            );
        }
        if projection.file_operation.is_some() {
            return self.render_file_operation_entry(row, continues, turn_live, window, cx);
        }
        let has_details = !projection.details.is_empty() || projection.details_pending;
        let expanded = has_details
            && self
                .timeline_command_expansion
                .get(&row.id)
                .copied()
                .unwrap_or(false);
        let progress = self.timeline_disclosure_progress(&row.id, expanded, window, cx);
        let toggle_id = row.id.clone();
        let turn_id = row.turn_id.clone();
        let (click_session_id, click_child_session_id) = self.disclosure_click_session_target();
        let target = self
            .session_search_highlight_for_rows(std::slice::from_ref(row))
            .map(|highlight| {
                session_search_highlighted_text(
                    timeline_activity::target(&projection.activity).to_string(),
                    &highlight.query,
                    session_search_keyword_highlight(highlight.active, cx),
                )
                .into_any_element()
            });
        let duration = timeline_activity::row_duration(
            row,
            &projection.activity,
            &self.active_timeline().items,
            cx,
        );
        let header = timeline_activity::header(
            format!("activity:{}", row.id),
            &projection.activity,
            timeline_activity::is_running(row, turn_live),
            has_details.then_some((expanded, progress)),
            target,
            duration,
            self.live_label_frame_gate.animating(),
            cx,
        )
        .tab_stop(has_details)
        .when(has_details, |this| {
            this.on_click(cx.listener(move |this, _, _, cx| {
                this.run_timeline_disclosure_action(
                    click_session_id.as_ref(),
                    click_child_session_id.as_ref(),
                    cx,
                    |this, _| {
                        this.set_timeline_disclosure(
                            toggle_id.clone(),
                            turn_id.as_deref(),
                            !expanded,
                        );
                    },
                );
            }))
        });
        let detail = if progress > 0.0 {
            let mut detail = v_flex()
                .w_full()
                .min_w_0()
                .flex_none()
                .pb_2()
                .gap_2()
                .children(self.render_activity_detail_blocks(&projection.details, &row.id, cx));
            if let Some(path) = row.file_path.clone() {
                detail = detail.child(
                    Button::new(format!("open-agent-file-operation:{}", row.id))
                        .xsmall()
                        .ghost()
                        .icon(IconName::FolderOpen)
                        .label(path.clone())
                        .tooltip(locale::text(
                            "Open file in Editor",
                            "在编辑器中打开文件",
                            "在編輯器中開啟檔案",
                        ))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_code_file(path.clone(), window, cx)
                        })),
                );
            }
            Some(timeline_disclosure_body(
                format!("activity-detail:{}", row.id),
                progress,
                detail.into_any_element(),
            ))
        } else {
            None
        };
        timeline_activity::row(
            &row.id,
            projection.activity.icon(),
            projection.activity.is_failed(),
            continues,
            header.into_any_element(),
            detail,
            cx,
        )
    }

    pub(in crate::app) fn render_command_execution_card(
        &mut self,
        row: &TimelineRow,
        permission_row: Option<&TimelineRow>,
        turn_live: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(command) =
            self.timeline_row_latest_item(row)
                .and_then(|item| match &item.payload {
                    TimelinePayload::Command(command) => Some(command.clone()),
                    _ => None,
                })
        else {
            return self.render_process_activity_line(row, turn_live, window, cx);
        };
        let expanded = self
            .timeline_command_expansion
            .get(&row.id)
            .copied()
            .unwrap_or(false);
        let progress = self.timeline_disclosure_progress(&row.id, expanded, window, cx);
        let failed = command.status == vibex_core::CommandStatus::Failed;
        let in_progress = command.status == vibex_core::CommandStatus::Started;
        let linked_permission = permission_row.and_then(|row| {
            self.permission_request_for_row(row)
                .map(|request| (row, request))
        });
        let waiting_for_confirmation = linked_permission
            .as_ref()
            .is_some_and(|(row, request)| permission_request_is_pending(row, request));
        let toggle_id = row.id.clone();
        let turn_id = row.turn_id.clone();
        let (click_session_id, click_child_session_id) = self.disclosure_click_session_target();
        let description = vibex_ui::timeline::command_description(&command);
        let has_description = description.is_some();
        let title = if let Some(description) = description {
            description
        } else if command.command.trim().is_empty() {
            locale::text("Command", "命令", "命令").to_string()
        } else {
            timeline_activity::display_command(&command.command).to_string()
        };
        let duration = (!in_progress)
            .then(|| {
                let projection = self.tool_card_projection_cached(row);
                timeline_activity::row_duration(
                    row,
                    &projection.activity,
                    &self.active_timeline().items,
                    cx,
                )
            })
            .flatten();
        let header = h_flex()
            .w_full()
            .min_w_0()
            .gap_2()
            .child(Icon::new(IconName::SquareTerminal).size_3p5().flex_none())
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .when(!has_description, |this| {
                        this.font_family(cx.theme().mono_font_family.clone())
                            .text_size(cx.theme().mono_font_size)
                    })
                    .when(has_description, |this| this.text_sm())
                    .child(title.clone()),
            )
            .children(duration)
            .when(in_progress && !waiting_for_confirmation, |this| {
                this.child(Spinner::new().xsmall())
            })
            .when(failed || waiting_for_confirmation, |this| {
                this.child(Self::render_process_status_badge(
                    if waiting_for_confirmation {
                        self.strings().agent_waiting_confirmation.to_string()
                    } else {
                        command_status_label(command.status).to_string()
                    },
                    failed,
                    waiting_for_confirmation,
                ))
            })
            .child(
                Icon::new(if expanded {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .size_3p5(),
            );
        let mut card = v_flex()
            .id(row.id.clone())
            .w_full()
            .min_w_0()
            .flex_none()
            .overflow_hidden()
            .child(
                Button::new(format!("command-card-header:{}", row.id))
                    .small()
                    .ghost()
                    .w_full()
                    .justify_start()
                    .text_color(if failed {
                        cx.theme().danger
                    } else {
                        cx.theme().muted_foreground
                    })
                    .accessibility_label(title)
                    .child(header)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.run_timeline_disclosure_action(
                            click_session_id.as_ref(),
                            click_child_session_id.as_ref(),
                            cx,
                            |this, _| {
                                this.set_timeline_disclosure(
                                    toggle_id.clone(),
                                    turn_id.as_deref(),
                                    !expanded,
                                );
                            },
                        );
                    })),
            );
        if progress > 0.0 {
            let projection = self.tool_card_projection_cached(row);
            let output = projection.details.first().and_then(|block| match block {
                ToolCardDetailBlock::Terminal { output, .. } => output.as_deref(),
                _ => None,
            });
            let detail = self.render_terminal_detail_card(
                format!("command-detail:{}", row.id),
                &command.command,
                command.cwd.as_deref(),
                output.filter(|_| !waiting_for_confirmation),
                command.exit_code,
                failed,
                in_progress && !waiting_for_confirmation,
                cx,
            );
            card = card.child(timeline_disclosure_body(
                format!("command-body:{}", row.id),
                progress,
                div()
                    .w_full()
                    .min_w_0()
                    .pl_6()
                    .py_2()
                    .child(detail)
                    .into_any_element(),
            ));
        }
        // Approval is actionable regardless of the command's disclosure state.
        if let Some((permission_row, request)) = linked_permission {
            card = card.child(self.render_permission_request_panel(
                permission_row,
                &request,
                true,
                cx,
            ));
        }
        card.into_any_element()
    }

    pub(in crate::app) fn render_file_operation_card(
        &mut self,
        row: &TimelineRow,
        turn_live: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.render_file_operation_entry(row, None, turn_live, window, cx)
    }

    pub(in crate::app) fn render_file_operation_entry(
        &mut self,
        row: &TimelineRow,
        continues: Option<bool>,
        turn_live: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let projection = self.tool_card_projection_cached(row);
        if let Some(frame) = self.timeline_phone_frame(row) {
            return self.render_phone_frame_entry(row, &frame, continues, turn_live, window, cx);
        }
        if let Some(image_path) = self.timeline_viewed_image_path(row, &projection.activity) {
            return self.render_viewed_image_activity_entry(
                row,
                &projection.activity,
                &image_path,
                continues,
                turn_live,
                window,
                cx,
            );
        }
        let Some((operation_path, preview)) =
            self.agent_file_diff_preview_cached_for_row(row, projection.file_operation.as_deref())
        else {
            return self.render_process_activity_entry(row, continues, turn_live, window, cx);
        };
        let expanded = self
            .timeline_command_expansion
            .get(&row.id)
            .copied()
            .unwrap_or(false);
        let progress = self.timeline_disclosure_progress(&row.id, expanded, window, cx);
        let toggle_id = row.id.clone();
        let turn_id = row.turn_id.clone();
        let (click_session_id, click_child_session_id) = self.disclosure_click_session_target();
        let open_path = agent_file_operation_preview_path(
            &operation_path,
            self.view_session()
                .map(|session| session.workspace_root.as_str()),
        );
        let statistics = preview.as_ref().map(|preview| {
            h_flex()
                .flex_none()
                .gap_2()
                .text_xs()
                .when(preview.added_lines > 0, |this| {
                    this.child(
                        div()
                            .text_color(cx.theme().success)
                            .child(format!("+{}", preview.added_lines)),
                    )
                })
                .when(preview.removed_lines > 0, |this| {
                    this.child(
                        div()
                            .text_color(cx.theme().danger)
                            .child(format!("−{}", preview.removed_lines)),
                    )
                })
                .into_any_element()
        });
        let target = self
            .session_search_highlight_for_rows(std::slice::from_ref(row))
            .map(|highlight| {
                session_search_highlighted_text(
                    timeline_activity::target(&projection.activity).to_string(),
                    &highlight.query,
                    session_search_keyword_highlight(highlight.active, cx),
                )
                .into_any_element()
            });
        let header = timeline_activity::header(
            format!("file-card-header:{}", row.id),
            &projection.activity,
            timeline_activity::is_running(row, turn_live),
            Some((expanded, progress)),
            target,
            statistics,
            self.live_label_frame_gate.animating(),
            cx,
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            this.run_timeline_disclosure_action(
                click_session_id.as_ref(),
                click_child_session_id.as_ref(),
                cx,
                |this, _| {
                    this.set_timeline_disclosure(toggle_id.clone(), turn_id.as_deref(), !expanded);
                },
            );
        }));
        let header = h_flex()
            .w_full()
            .min_w_0()
            .child(div().flex_1().min_w_0().child(header))
            .when_some(open_path, |this, path| {
                this.child(
                    Button::new(format!("open-agent-file-card:{}", row.id))
                        .xsmall()
                        .ghost()
                        .icon(IconName::FolderOpen)
                        .tooltip(locale::text(
                            "Open file in Editor",
                            "在编辑器中打开文件",
                            "在編輯器中開啟檔案",
                        ))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_code_file(path.clone(), window, cx)
                        })),
                )
            })
            .into_any_element();
        let detail = if progress > 0.0 {
            let detail = if let Some(preview) = preview {
                let scroll = self.agent_file_diff_scroll_handle(&row.id);
                self.render_agent_file_diff_preview(&preview, &scroll, cx)
            } else {
                v_flex()
                    .min_w_0()
                    .gap_2()
                    .children(self.render_activity_detail_blocks(&projection.details, &row.id, cx))
                    .into_any_element()
            };
            Some(timeline_disclosure_body(
                format!("file-body:{}", row.id),
                progress,
                div()
                    .w_full()
                    .min_w_0()
                    .pb_2()
                    .child(detail)
                    .into_any_element(),
            ))
        } else {
            None
        };
        timeline_activity::row(
            &row.id,
            projection.activity.icon(),
            projection.activity.is_failed(),
            continues,
            header,
            detail,
            cx,
        )
    }

    pub(in crate::app) fn render_agent_file_diff_preview(
        &self,
        preview: &AgentFileDiffPreview,
        scroll: &gpui::ScrollHandle,
        cx: &Context<Self>,
    ) -> AnyElement {
        if preview.lines.is_empty() {
            return div()
                .border_t_1()
                .border_color(cx.theme().border.opacity(0.72))
                .px_3()
                .py_3()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(locale::text(
                    "No text changes",
                    "没有文本变化",
                    "沒有文字變更",
                ))
                .into_any_element();
        }
        let total_lines = preview.lines.len();
        let window = agent_file_diff_virtual_window(total_lines, scroll.offset().y);
        let rows = preview.lines[window.clone()]
            .iter()
            .map(|line| {
                let (prefix, background, foreground) = match line.kind {
                    AgentFileDiffLineKind::Context => (
                        " ",
                        cx.theme().transparent,
                        cx.theme().foreground.opacity(0.82),
                    ),
                    AgentFileDiffLineKind::Add => {
                        ("+", cx.theme().success.opacity(0.11), cx.theme().success)
                    }
                    AgentFileDiffLineKind::Delete => {
                        ("-", cx.theme().danger.opacity(0.11), cx.theme().danger)
                    }
                    AgentFileDiffLineKind::Omitted => (
                        "…",
                        cx.theme().muted.opacity(0.42),
                        cx.theme().muted_foreground,
                    ),
                };
                h_flex()
                    .h(px(AGENT_FILE_DIFF_ROW_HEIGHT_PX))
                    .min_w_full()
                    .flex_none()
                    .items_center()
                    .bg(background)
                    .px_2()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(cx.theme().mono_font_size)
                    .font_weight(code_font_weight(cx))
                    .line_height(gpui::relative(1.5))
                    .text_color(foreground)
                    .child(div().w(px(18.0)).flex_none().child(prefix))
                    .child(div().whitespace_nowrap().child(line.text.clone()))
                    .into_any_element()
            })
            .collect::<Vec<_>>();
        if window.start == 0 && window.end >= total_lines {
            render_agent_file_diff_scroll_area(rows, scroll, cx)
        } else {
            render_agent_file_diff_virtualized_scroll_area(
                rows,
                window,
                total_lines,
                preview.max_line_chars,
                scroll,
                cx.weak_entity(),
                cx,
            )
        }
    }

    /// Applies one goal-control action to the selected session's live Agent.
    ///
    /// Goal state changes arrive back through the session event pump and the
    /// live timeline stream, so the card refreshes without a manual reload.
    pub(in crate::app) fn control_session_goal(
        &mut self,
        action: GoalAction,
        objective: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(session_id) = self.selected_session_id.clone() else {
            return;
        };
        // Goal control is a session-scoped write, so it has to reach the
        // authority that owns the session: the embedded runtime answers for its
        // own rows, and a paired authority answers over the backend facade. A
        // parked embedded runtime never saw a remote session, so reading the
        // field directly would fail here with `session_not_found`.
        let request = AgentGoalControlRequest {
            session_id: session_id.clone(),
            action,
            objective,
            expected_revision: None,
            correlation_id: None,
        };
        let runner = match self.local_authority() {
            Some(runtime) => gpui_tokio::Tokio::spawn(cx, async move {
                runtime.agent().manager().control_goal(request).await
            }),
            None => {
                let Some(backend) = self.backend.clone() else {
                    self.agent_error = Some(
                        locale::text(
                            "Local runtime is not ready",
                            "本地运行时尚未就绪",
                            "本地執行時尚未就緒",
                        )
                        .to_string(),
                    );
                    cx.notify();
                    return;
                };
                gpui_tokio::Tokio::spawn(cx, async move {
                    backend
                        .agent()
                        .control_goal(MutationRequest::new(request))
                        .await
                        .map_err(backend_error_to_vibex)
                })
            }
        };
        self.agent_error = None;
        cx.spawn(async move |entity, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                match &outcome {
                    Ok(Ok(_)) => {}
                    Ok(Err(error)) => {
                        this.agent_error = Some(format!("{}: {}", error.code, error.message));
                    }
                    Err(error) => {
                        this.agent_error = Some(format!("Agent action failed: {error}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(in crate::app) fn render_image_generation_card(
        &mut self,
        row: &TimelineRow,
        turn_live: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(image) = self
            .timeline_row_latest_item(row)
            .and_then(|item| match &item.payload {
                vibex_core::TimelinePayload::ImageGeneration(image) => Some(image.clone()),
                _ => None,
            })
        else {
            return self.render_process_activity_line(row, turn_live, window, cx);
        };
        let workspace_root = self
            .selected_session_id
            .as_ref()
            .and_then(|session_id| self.registered_session(session_id.as_str()))
            .map(|session| session.workspace_root.as_str());
        let preview_source = image
            .image_reference
            .as_deref()
            .and_then(|reference| generated_image_preview_source(reference, workspace_root));
        let in_progress = matches!(
            image.status,
            vibex_core::ToolCallStatus::Started | vibex_core::ToolCallStatus::Progress
        );
        let failed = image.status == vibex_core::ToolCallStatus::Failed;
        let has_details = in_progress || failed || image.image_reference.is_some();
        let expanded = has_details
            && self
                .timeline_command_expansion
                .get(&row.id)
                .copied()
                .unwrap_or(false);
        let toggle_id = row.id.clone();
        let measured_turn_id = row.turn_id.clone();
        let (click_session_id, click_child_session_id) = self.disclosure_click_session_target();
        let card_bg = theme::semantic_color("card", cx.theme().is_dark());
        let summary = if image.summary.trim().is_empty() {
            locale::text("Image generation", "图片生成", "圖片生成").to_string()
        } else {
            image.summary.clone()
        };

        v_flex()
            .id(row.id.clone())
            .w_full()
            .min_w_0()
            .flex_none()
            .overflow_hidden()
            .rounded_lg()
            .border_1()
            .border_color(if failed {
                cx.theme().danger.opacity(0.38)
            } else {
                cx.theme().border
            })
            .bg(card_bg.opacity(0.72))
            .child(
                h_flex()
                    .id(SharedString::from(format!("image-card-header:{}", row.id)))
                    .w_full()
                    .min_w_0()
                    .min_h(px(40.0))
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .when(has_details, |this| {
                        this.cursor_pointer()
                            .hover(|style| style.bg(cx.theme().muted.opacity(0.35)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.run_timeline_disclosure_action(
                                    click_session_id.as_ref(),
                                    click_child_session_id.as_ref(),
                                    cx,
                                    |this, _| {
                                        this.set_timeline_disclosure(
                                            toggle_id.clone(),
                                            measured_turn_id.as_deref(),
                                            !expanded,
                                        );
                                    },
                                );
                            }))
                    })
                    .child(
                        Icon::default()
                            .path("icons/vibex/image.svg")
                            .size(px(15.0))
                            .flex_none()
                            .text_color(if failed {
                                cx.theme().danger
                            } else {
                                cx.theme().muted_foreground
                            }),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_medium()
                            .child(summary.clone()),
                    )
                    .when(has_details, |this| {
                        this.child(
                            Icon::new(if expanded {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            })
                            .size(px(14.0))
                            .flex_none()
                            .text_color(cx.theme().muted_foreground),
                        )
                    })
                    .child(Self::render_process_status_badge(
                        agent_activity_status_label(image.status).to_string(),
                        failed,
                        in_progress,
                    )),
            )
            .when(expanded, |this| {
                this.child(
                    v_flex()
                        .w_full()
                        .min_w_0()
                        .gap_2()
                        .border_t_1()
                        .border_color(cx.theme().border.opacity(0.72))
                        .p_3()
                        .when(in_progress, |this| {
                            this.child(
                                h_flex()
                                    .h(px(120.0))
                                    .w_full()
                                    .items_center()
                                    .justify_center()
                                    .gap_2()
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(
                                        ProgressCircle::new(format!(
                                            "image-generation-progress:{}",
                                            row.id
                                        ))
                                        .size(px(22.0)),
                                    )
                                    .child(summary.clone()),
                            )
                        })
                        .when_some(preview_source.clone(), |this, source| {
                            let preview = match source {
                                GeneratedImagePreviewSource::Local(path) => img(path),
                                GeneratedImagePreviewSource::Remote(url) => img(url),
                            };
                            this.child(
                                div()
                                    .w_full()
                                    .h(px(240.0))
                                    .overflow_hidden()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(cx.theme().border.opacity(0.72))
                                    .bg(cx.theme().muted.opacity(0.28))
                                    .child(preview.size_full().object_fit(ObjectFit::Contain)),
                            )
                        })
                        .when(
                            !in_progress
                                && preview_source.is_none()
                                && image.image_reference.is_some(),
                            |this| {
                                this.child(
                                    self.render_process_detail(
                                        format!("image-reference:{}", row.id),
                                        locale::text("Image reference", "图片引用", "圖片參照")
                                            .to_string(),
                                        image.image_reference.clone().unwrap_or_default(),
                                        cx,
                                    ),
                                )
                            },
                        )
                        .when(failed, |this| {
                            this.child(
                                div()
                                    .text_sm()
                                    .text_color(cx.theme().danger)
                                    .child(summary.clone()),
                            )
                        }),
                )
            })
            .into_any_element()
    }

    pub(in crate::app) fn render_error_row(
        &mut self,
        row: &TimelineRow,
        conversation_conclusion: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let recoverable = match self.timeline_row_latest_item(row).map(|item| &item.payload) {
            Some(vibex_core::TimelinePayload::Error(error)) => error.recoverable,
            _ => false,
        };
        let locale = self.resolved_locale();
        let message = if row.body.is_empty() {
            row.title.clone()
        } else {
            row.body.clone()
        };
        let message =
            vibex_ui::error_copy::timeline_error_message(locale.shared(), &row.title, &message);
        if conversation_conclusion {
            // Tauri parity: `AgentConclusion` error tone text block with hover timestamp.
            let timestamp = self.timeline_row_timestamp(row);
            let hover_group: SharedString = format!("timeline-conclusion-{}", row.id).into();
            let tone = if recoverable {
                cx.theme().warning
            } else {
                cx.theme().danger
            };
            let highlighted_message = self.session_search_highlighted_row_text(row, message, cx);
            return v_flex()
                .id(row.id.clone())
                .w_full()
                .min_w_0()
                .gap_1()
                .group(hover_group.clone())
                .child(
                    div()
                        .min_w_0()
                        .text_sm()
                        .line_height(gpui::relative(1.5))
                        .text_color(tone)
                        .child(highlighted_message),
                )
                .when_some(timestamp, |this, timestamp| {
                    this.child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .opacity(0.0)
                            .group_hover(hover_group, |style| style.opacity(1.0))
                            .child(format_timeline_hover_time(timestamp, locale)),
                    )
                })
                .into_any_element();
        }
        // Tauri parity: `AgentProcessErrorEvent` — tinted warning/destructive block.
        let tone = if recoverable {
            cx.theme().warning
        } else {
            cx.theme().danger
        };
        let label = if recoverable {
            locale::text("Warning", "警告", "警告")
        } else {
            locale::text("Error", "错误", "錯誤")
        };
        let highlighted_message = self.session_search_highlighted_row_text(row, message, cx);
        div()
            .id(row.id.clone())
            .w_full()
            .min_w_0()
            .rounded_lg()
            .border_1()
            .border_color(tone.opacity(0.30))
            .bg(tone.opacity(0.10))
            .px_3()
            .py_2()
            .text_sm()
            .line_height(gpui::relative(1.5))
            .text_color(tone)
            .child(
                h_flex()
                    .min_w_0()
                    .flex_wrap()
                    .items_baseline()
                    .gap_1()
                    .child(div().flex_none().font_medium().child(label))
                    .child(div().flex_none().opacity(0.70).child("·"))
                    .child(div().min_w_0().child(highlighted_message)),
            )
            .into_any_element()
    }

    pub(in crate::app) fn render_fallback_process_row(
        &mut self,
        row: &TimelineRow,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // Codex-parity: notices render as a single muted icon line.
        let icon = match row.kind {
            TimelineRowKind::GitNotice => Icon::default().path("icons/vibex/git-branch.svg"),
            _ => Icon::new(IconName::Info),
        };
        let summary = if row.body.is_empty() {
            row.title.clone()
        } else {
            row.body.clone()
        };
        let highlighted_summary = self.session_search_highlighted_row_text(row, summary, cx);
        Marker::new()
            .id(row.id.clone())
            .child(MarkerIcon::new().child(icon.size(px(14.0)).flex_none()))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .child(highlighted_summary),
            )
            .into_any_element()
    }

    pub(in crate::app) fn render_process_status_badge(
        label: String,
        failed: bool,
        in_progress: bool,
    ) -> AnyElement {
        // shadcn Badge parity: a compact, rounded-full status pill with an
        // explicit palette color, so the kit owns the metrics and the state
        // stays legible in every theme.
        let color = if failed {
            ColorName::Red
        } else if in_progress {
            ColorName::Neutral
        } else {
            ColorName::Gray
        };
        Tag::color(color)
            .xsmall()
            .rounded_full()
            .h(px(20.0))
            .px_2()
            .font_medium()
            .child(label.to_uppercase())
            .into_any_element()
    }

    pub(in crate::app) fn render_process_detail_value(
        &self,
        id: String,
        value: String,
        cx: &App,
    ) -> AnyElement {
        div()
            .min_w_0()
            .max_h(px(160.0))
            // Key the lazy scroll region explicitly by `id` so repeated detail
            // boxes keep independent `ScrollHandle`s without poisoning
            // `TimelineSurfaceView::splice_cached` while idle.
            .overflow_y_lazy_scrollbar(id)
            .rounded_md()
            .bg(cx.theme().muted.opacity(0.55))
            .px(px(10.0))
            .py_2()
            .scroll_gutter()
            .font_family(cx.theme().mono_font_family.clone())
            .text_size(cx.theme().mono_font_size)
            .font_weight(code_font_weight(cx))
            .line_height(gpui::relative(1.5))
            .text_color(cx.theme().foreground)
            .child(value)
            .into_any_element()
    }

    pub(in crate::app) fn render_process_detail(
        &self,
        id: String,
        label: String,
        value: String,
        cx: &App,
    ) -> AnyElement {
        v_flex()
            .min_w_0()
            .child(
                div()
                    .mb_1()
                    .text_xs()
                    .font_medium()
                    .text_color(cx.theme().muted_foreground)
                    .child(label.to_uppercase()),
            )
            .child(self.render_process_detail_value(id, value, cx))
            .into_any_element()
    }

    /// Compact details stay on the activity's text column. Each bounded body
    /// retains the full invocation or result and offers an explicit copy action.
    pub(in crate::app) fn render_activity_detail_blocks(
        &self,
        blocks: &[ToolCardDetailBlock],
        row_id: &str,
        cx: &App,
    ) -> Vec<AnyElement> {
        blocks
            .iter()
            .enumerate()
            .map(|(index, block)| {
                let section = |name: &str, label: &str, value: &str| {
                    timeline_activity::detail(
                        format!("activity:{row_id}:{index}:{name}"),
                        label,
                        value,
                        value,
                        cx,
                    )
                };
                match block {
                    ToolCardDetailBlock::Invocation { value, raw } => timeline_activity::detail(
                        format!("activity:{row_id}:{index}:input"),
                        locale::text("Input", "输入", "輸入"),
                        value,
                        raw,
                        cx,
                    ),
                    ToolCardDetailBlock::Terminal {
                        command,
                        cwd,
                        output,
                        exit_code,
                        failed,
                        ..
                    } => {
                        let cwd = timeline_tool_detail::command_cwd(
                            cwd.as_deref(),
                            self.view_session()
                                .map(|session| session.workspace_root.as_str()),
                        );
                        let exit_code = exit_code.filter(|code| *code != 0);
                        v_flex()
                            .w_full()
                            .min_w_0()
                            .gap_2()
                            .child(section(
                                "command",
                                locale::text("Command", "命令", "命令"),
                                command,
                            ))
                            .children(output.iter().map(|value| {
                                section("output", locale::text("Output", "输出", "輸出"), value)
                            }))
                            .when(cwd.is_some() || exit_code.is_some(), |this| {
                                this.child(
                                    h_flex()
                                        .min_w_0()
                                        .flex_wrap()
                                        .gap_2()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .children(cwd.map(|path| {
                                            div().min_w_0().truncate().child(path.to_string())
                                        }))
                                        .children(exit_code.map(|code| {
                                            div()
                                                .flex_none()
                                                .when(*failed, |this| {
                                                    this.text_color(cx.theme().danger)
                                                })
                                                .child(format!(
                                                    "{} {code}",
                                                    locale::text("Exit", "退出码", "結束代碼")
                                                ))
                                        })),
                                )
                            })
                            .into_any_element()
                    }
                    ToolCardDetailBlock::Search { query, result, .. } => v_flex()
                        .w_full()
                        .min_w_0()
                        .gap_2()
                        .child(section(
                            "query",
                            locale::text("Query", "查询", "查詢"),
                            query,
                        ))
                        .children(result.iter().map(|value| {
                            section("result", locale::text("Results", "结果", "結果"), value)
                        }))
                        .into_any_element(),
                    ToolCardDetailBlock::File { path, summary } => v_flex()
                        .w_full()
                        .min_w_0()
                        .gap_2()
                        .child(section("path", locale::text("Path", "路径", "路徑"), path))
                        .children(summary.iter().map(|value| {
                            section("summary", locale::text("Summary", "摘要", "摘要"), value)
                        }))
                        .into_any_element(),
                    ToolCardDetailBlock::Mono { label, value }
                    | ToolCardDetailBlock::Text { label, value, .. } => {
                        section("value", label, value)
                    }
                    ToolCardDetailBlock::Rows { .. } => v_flex()
                        .min_w_0()
                        .children(self.render_tool_detail_blocks(
                            std::slice::from_ref(block),
                            row_id,
                            cx,
                        ))
                        .into_any_element(),
                }
            })
            .collect()
    }

    /// Expanded tool-activity content, projected into typed blocks so each
    /// tool kind renders its own presentation: command execution as a
    /// terminal card, structured input/output as labeled mono sections.
    pub(in crate::app) fn render_tool_detail_blocks(
        &self,
        blocks: &[ToolCardDetailBlock],
        row_id: &str,
        cx: &App,
    ) -> Vec<AnyElement> {
        blocks
            .iter()
            .enumerate()
            .map(|(index, block)| match block {
                ToolCardDetailBlock::Invocation { value, .. } => self.render_process_detail(
                    format!("tool-detail:{row_id}:{index}:input"),
                    locale::text("Input", "输入", "輸入").to_string(),
                    value.clone(),
                    cx,
                ),
                ToolCardDetailBlock::Terminal {
                    command,
                    cwd,
                    output,
                    exit_code,
                    failed,
                    in_progress,
                } => self.render_terminal_detail_card(
                    format!("terminal:{row_id}:{index}"),
                    command,
                    cwd.as_deref(),
                    output.as_deref(),
                    *exit_code,
                    *failed,
                    *in_progress,
                    cx,
                ),
                ToolCardDetailBlock::Search {
                    query,
                    result,
                    failed,
                } => {
                    let field_border = if *failed {
                        cx.theme().danger.opacity(0.32)
                    } else {
                        cx.theme().border.opacity(0.72)
                    };
                    v_flex()
                        .min_w_0()
                        .gap_1()
                        .child(
                            h_flex()
                                .min_w_0()
                                .gap_2()
                                .rounded_md()
                                .border_1()
                                .border_color(field_border)
                                .bg(cx.theme().muted.opacity(if cx.theme().is_dark() {
                                    0.42
                                } else {
                                    0.36
                                }))
                                .px_2p5()
                                .py_1p5()
                                .child(
                                    Icon::new(IconName::Search)
                                        .size(px(13.0))
                                        .flex_none()
                                        .text_color(cx.theme().muted_foreground),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex_1()
                                        .truncate()
                                        .font_family(cx.theme().mono_font_family.clone())
                                        .font_weight(code_font_weight(cx))
                                        .text_size(cx.theme().mono_font_size)
                                        .text_color(cx.theme().foreground)
                                        .child(query.clone()),
                                ),
                        )
                        .children(result.iter().map(|result| {
                            div()
                                .min_w_0()
                                .text_sm()
                                .line_height(gpui::relative(1.5))
                                .text_color(cx.theme().muted_foreground)
                                .child(result.clone())
                        }))
                        .into_any_element()
                }
                ToolCardDetailBlock::File { path, summary } => v_flex()
                    .min_w_0()
                    .gap_1()
                    .child(
                        h_flex()
                            .min_w_0()
                            .gap_2()
                            .rounded_md()
                            .border_1()
                            .border_color(cx.theme().border.opacity(0.72))
                            .bg(cx.theme().muted.opacity(if cx.theme().is_dark() {
                                0.42
                            } else {
                                0.36
                            }))
                            .px_2p5()
                            .py_1p5()
                            .child(
                                Icon::default()
                                    .path("icons/vibex/file-text.svg")
                                    .size(px(13.0))
                                    .flex_none()
                                    .text_color(cx.theme().muted_foreground),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .font_weight(code_font_weight(cx))
                                    .text_size(cx.theme().mono_font_size)
                                    .text_color(cx.theme().foreground)
                                    .child(path.clone()),
                            ),
                    )
                    .children(summary.iter().map(|summary| {
                        div()
                            .min_w_0()
                            .text_sm()
                            .line_height(gpui::relative(1.5))
                            .text_color(cx.theme().muted_foreground)
                            .child(summary.clone())
                    }))
                    .into_any_element(),
                ToolCardDetailBlock::Mono { label, value } => self.render_process_detail(
                    format!("tool-detail:{row_id}:{index}:mono"),
                    label.clone(),
                    value.clone(),
                    cx,
                ),
                ToolCardDetailBlock::Rows { rows } => v_flex()
                    .min_w_0()
                    .gap_1()
                    .children(rows.iter().map(|(key, value)| {
                        let glyph = match key.as_str() {
                            "completed" => Icon::new(IconName::CircleCheck)
                                .size(px(14.0))
                                .text_color(cx.theme().success)
                                .into_any_element(),
                            "failed" => Icon::new(IconName::CircleX)
                                .size(px(14.0))
                                .text_color(cx.theme().danger)
                                .into_any_element(),
                            "running" => Icon::new(IconName::LoaderCircle)
                                .size(px(14.0))
                                .text_color(cx.theme().accent)
                                .into_any_element(),
                            _ => div()
                                .size(px(10.0))
                                .rounded_full()
                                .border_1()
                                .border_color(cx.theme().muted_foreground.opacity(0.50))
                                .into_any_element(),
                        };
                        h_flex()
                            .min_w_0()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(14.0))
                                    .child(glyph),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .text_sm()
                                    .text_color(cx.theme().foreground)
                                    .child(value.clone()),
                            )
                    }))
                    .into_any_element(),
                ToolCardDetailBlock::Text {
                    label,
                    value,
                    accent,
                } => v_flex()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        div()
                            .text_xs()
                            .font_medium()
                            .text_color(cx.theme().muted_foreground)
                            .child(label.to_uppercase()),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .text_sm()
                            .text_color(if *accent {
                                cx.theme().foreground
                            } else {
                                cx.theme().muted_foreground
                            })
                            .child(value.clone()),
                    )
                    .into_any_element(),
            })
            .collect()
    }

    /// Terminal-style execution card: prompt row with the command, bounded
    /// scrollable output body, and a cwd / exit footer.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn render_terminal_detail_card(
        &self,
        id: String,
        command: &str,
        cwd: Option<&str>,
        output: Option<&str>,
        exit_code: Option<i32>,
        failed: bool,
        in_progress: bool,
        cx: &App,
    ) -> AnyElement {
        let prompt_color = if failed {
            cx.theme().danger
        } else {
            cx.theme().success
        };
        let card_surface = cx
            .theme()
            .muted
            .opacity(if cx.theme().is_dark() { 0.42 } else { 0.36 });
        let output_surface =
            cx.theme()
                .background
                .opacity(if cx.theme().is_dark() { 0.55 } else { 0.65 });
        let output_scroll_id = format!("{id}:output");
        v_flex()
            .id(SharedString::from(id))
            .min_w_0()
            .overflow_hidden()
            .rounded_md()
            .border_1()
            .border_color(if failed {
                cx.theme().danger.opacity(0.32)
            } else {
                cx.theme().border.opacity(0.72)
            })
            .bg(card_surface)
            .child(
                h_flex()
                    .min_w_0()
                    .gap_2()
                    .px_2p5()
                    .py_1p5()
                    .child(
                        div()
                            .flex_none()
                            .font_family(cx.theme().mono_font_family.clone())
                            .font_weight(code_font_weight(cx))
                            .text_size(cx.theme().mono_font_size)
                            .text_color(prompt_color)
                            .child("$"),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .font_family(cx.theme().mono_font_family.clone())
                            .font_weight(code_font_weight(cx))
                            .text_size(cx.theme().mono_font_size)
                            .line_height(gpui::relative(1.5))
                            .text_color(cx.theme().foreground)
                            .child(command.to_string()),
                    ),
            )
            .when_some(
                output.filter(|output| !output.trim().is_empty()),
                |this, output| {
                    this.child(
                        div()
                            .min_w_0()
                            .max_h(px(200.0))
                            // Key the lazy scroll region explicitly so repeated
                            // terminal cards keep independent scroll handles
                            // without poisoning `TimelineSurfaceView::splice_cached`.
                            .overflow_y_lazy_scrollbar(output_scroll_id)
                            .border_t_1()
                            .border_color(cx.theme().border.opacity(0.52))
                            .bg(output_surface)
                            .px_2p5()
                            .py_2()
                            .scroll_gutter()
                            .font_family(cx.theme().mono_font_family.clone())
                            .font_weight(code_font_weight(cx))
                            .text_size(cx.theme().mono_font_size)
                            .line_height(gpui::relative(1.45))
                            .text_color(cx.theme().muted_foreground)
                            .child(output.to_string()),
                    )
                },
            )
            .child(
                h_flex()
                    .min_w_0()
                    .flex_wrap()
                    .gap_x_3()
                    .gap_y_1()
                    .border_t_1()
                    .border_color(cx.theme().border.opacity(0.52))
                    .px_2p5()
                    .py_1p5()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .children(cwd.map(|cwd| {
                        h_flex()
                            .min_w_0()
                            .gap_1()
                            .child(Icon::new(IconName::Folder).size(px(12.0)).flex_none())
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .child(cwd.to_string()),
                            )
                            .into_any_element()
                    }))
                    .children(exit_code.map(|exit_code| {
                        h_flex()
                            .flex_none()
                            .gap_1()
                            .text_color(if exit_code == 0 {
                                cx.theme().success
                            } else {
                                cx.theme().danger
                            })
                            .child(
                                Icon::new(if exit_code == 0 {
                                    IconName::Check
                                } else {
                                    IconName::Close
                                })
                                .size(px(12.0))
                                .flex_none(),
                            )
                            .child(
                                div()
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .child(format!(
                                        "{} {exit_code}",
                                        locale::text("exit", "退出码", "結束代碼")
                                    )),
                            )
                            .into_any_element()
                    }))
                    .when(in_progress, |this| {
                        this.child(
                            h_flex()
                                .flex_none()
                                .gap_1()
                                .text_color(cx.theme().accent)
                                .child(Icon::new(IconName::LoaderCircle).size(px(12.0)).flex_none())
                                .child(div().child(locale::text("running…", "运行中…", "執行中…"))),
                        )
                    }),
            )
            .into_any_element()
    }

    pub(in crate::app) fn render_permission_request_card(
        &mut self,
        row: &TimelineRow,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(request) = self.permission_request_for_row(row) else {
            return self.render_fallback_process_row(row, cx);
        };
        self.render_permission_request_panel(row, &request, false, cx)
    }

    pub(in crate::app) fn render_elicitation_field(
        &mut self,
        request_id: &str,
        field: &ElicitationField,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let field_label = if field.required {
            format!("{} *", field.title)
        } else {
            field.title.clone()
        };
        let control = match &field.kind {
            ElicitationFieldKind::Text { options, .. } if !options.is_empty() => {
                let mut choices = Vec::with_capacity(options.len());
                for (index, option) in options.iter().enumerate() {
                    let selected = self
                        .elicitation
                        .drafts
                        .get(request_id)
                        .and_then(|draft| draft.text(&field.id))
                        .is_some_and(|value| value == option.value);
                    let draft_id = request_id.to_string();
                    let field_id = field.id.clone();
                    let value = option.value.clone();
                    let mut button = Button::new(format!(
                        "desktop-elicitation-choice:{request_id}:{}:{index}",
                        field.id
                    ))
                    .small()
                    .label(option.title.clone())
                    .disabled(self.agent_action_pending)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(draft) = this.elicitation.drafts.get_mut(&draft_id) {
                            draft.select_option(field_id.clone(), value.clone());
                            cx.notify();
                        }
                    }));
                    button = if selected {
                        button.primary().icon(IconName::Check)
                    } else {
                        button.secondary()
                    };
                    choices.push(
                        v_flex()
                            .min_w(px(156.0))
                            .gap_1()
                            .child(button)
                            .when_some(option.description.clone(), |this, description| {
                                this.child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(description),
                                )
                            })
                            .into_any_element(),
                    );
                }
                h_flex()
                    .w_full()
                    .min_w_0()
                    .flex_wrap()
                    .items_start()
                    .gap_2()
                    .children(choices)
                    .into_any_element()
            }
            ElicitationFieldKind::Text { .. }
            | ElicitationFieldKind::Number { .. }
            | ElicitationFieldKind::Integer { .. } => {
                let key = Self::elicitation_input_key(request_id, &field.id);
                self.elicitation
                    .inputs
                    .get(&key)
                    .map(|input| Input::new(input).w_full().into_any_element())
                    .unwrap_or_else(|| div().into_any_element())
            }
            ElicitationFieldKind::Boolean { default } => {
                let checked = self
                    .elicitation
                    .drafts
                    .get(request_id)
                    .and_then(|draft| draft.boolean(&field.id))
                    .or(*default)
                    .unwrap_or(false);
                let draft_id = request_id.to_string();
                let field_id = field.id.clone();
                Switch::new(SharedString::from(format!(
                    "desktop-elicitation-boolean:{request_id}:{}",
                    field.id
                )))
                .checked(checked)
                .disabled(self.agent_action_pending)
                .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                    if let Some(draft) = this.elicitation.drafts.get_mut(&draft_id) {
                        draft.set_boolean(field_id.clone(), *checked);
                        cx.notify();
                    }
                }))
                .into_any_element()
            }
            ElicitationFieldKind::MultiSelect { options, .. } => {
                let mut choices = Vec::with_capacity(options.len());
                for (index, option) in options.iter().enumerate() {
                    let selected = self
                        .elicitation
                        .drafts
                        .get(request_id)
                        .is_some_and(|draft| draft.multi_selected(&field.id, &option.value));
                    let draft_id = request_id.to_string();
                    let field_id = field.id.clone();
                    let value = option.value.clone();
                    let mut button = Button::new(format!(
                        "desktop-elicitation-multi:{request_id}:{}:{index}",
                        field.id
                    ))
                    .small()
                    .label(option.title.clone())
                    .disabled(self.agent_action_pending)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(draft) = this.elicitation.drafts.get_mut(&draft_id) {
                            draft.toggle_multi_option(field_id.clone(), value.clone());
                            cx.notify();
                        }
                    }));
                    button = if selected {
                        button.primary().icon(IconName::Check)
                    } else {
                        button.secondary()
                    };
                    choices.push(
                        v_flex()
                            .min_w(px(156.0))
                            .gap_1()
                            .child(button)
                            .when_some(option.description.clone(), |this, description| {
                                this.child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(description),
                                )
                            })
                            .into_any_element(),
                    );
                }
                h_flex()
                    .w_full()
                    .min_w_0()
                    .flex_wrap()
                    .items_start()
                    .gap_2()
                    .children(choices)
                    .into_any_element()
            }
            ElicitationFieldKind::Unsupported { schema_type } => h_flex()
                .min_h(px(32.0))
                .items_center()
                .gap_2()
                .text_sm()
                .text_color(cx.theme().warning)
                .child(Icon::new(IconName::TriangleAlert).size(px(14.0)))
                .child(locale::text_filled(
                    "Unavailable: {schema_type}",
                    "不可用：{schema_type}",
                    "不可用：{schema_type}",
                    &[("schema_type", schema_type.clone())],
                ))
                .into_any_element(),
        };
        v_flex()
            .w_full()
            .min_w_0()
            .gap_1()
            .child(div().text_sm().font_medium().child(field_label))
            .when_some(field.description.clone(), |this, description| {
                this.child(
                    div()
                        .text_xs()
                        .line_height(gpui::relative(1.5))
                        .text_color(cx.theme().muted_foreground)
                        .child(description),
                )
            })
            .child(control)
            .into_any_element()
    }

    pub(in crate::app) fn render_elicitation_request_card(
        &mut self,
        row: &TimelineRow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(request) = self.elicitation_request_for_row(row) else {
            return self.render_fallback_process_row(row, cx);
        };
        let pending = elicitation_request_is_pending(row, &request);
        let title = request
            .title
            .clone()
            .unwrap_or_else(|| locale::text("Input requested", "需要输入", "需要輸入").to_string());
        if !pending {
            return self.render_settled_elicitation_row(row, &request, cx);
        }
        self.ensure_elicitation_form(&request, window, cx);
        let request_id = request.id.to_string();
        let can_submit = !request.fields.iter().any(|field| {
            field.required && matches!(&field.kind, ElicitationFieldKind::Unsupported { .. })
        });
        let fields = request
            .fields
            .iter()
            .map(|field| self.render_elicitation_field(&request_id, field, cx))
            .collect::<Vec<_>>();
        let decline_request = request.clone();
        let submit_request = request.clone();
        v_flex()
            .id(row.id.clone())
            .w_full()
            .min_w_0()
            .gap_3()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().warning.opacity(0.42))
            .bg(cx
                .theme()
                .warning
                .opacity(if cx.theme().is_dark() { 0.07 } else { 0.04 }))
            .p_3()
            .child(
                v_flex()
                    .min_w_0()
                    .gap_1()
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(Icon::new(IconName::Info).size(px(16.0)))
                            .child(div().font_semibold().child(title)),
                    )
                    .child(
                        div()
                            .text_sm()
                            .line_height(gpui::relative(1.5))
                            .child(request.message.clone()),
                    )
                    .when_some(request.description.clone(), |this, description| {
                        this.when(description.trim() != request.message.trim(), |this| {
                            this.child(
                                div()
                                    .text_sm()
                                    .line_height(gpui::relative(1.5))
                                    .text_color(cx.theme().muted_foreground)
                                    .child(description),
                            )
                        })
                    }),
            )
            .children(fields)
            .child(
                h_flex()
                    .w_full()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new(format!("desktop-elicitation-decline:{request_id}"))
                            .small()
                            .secondary()
                            .icon(IconName::Close)
                            .label(locale::text("Decline", "拒绝", "拒絕"))
                            .disabled(self.agent_action_pending)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.resolve_elicitation(
                                    decline_request.clone(),
                                    ElicitationResolutionAction::Decline,
                                    cx,
                                )
                            })),
                    )
                    .child(
                        Button::new(format!("desktop-elicitation-submit:{request_id}"))
                            .small()
                            .primary()
                            .icon(IconName::Check)
                            .label(locale::text("Submit", "提交", "提交"))
                            .disabled(self.agent_action_pending || !can_submit)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.resolve_elicitation(
                                    submit_request.clone(),
                                    ElicitationResolutionAction::Accept,
                                    cx,
                                )
                            })),
                    ),
            )
            .into_any_element()
    }

    /// A settled elicitation reads as history, not as a form.
    ///
    /// The collapsed row keeps the question and the recorded answer on the
    /// timeline so the exchange is legible without opening anything; the full
    /// question, its description, and every field answer sit one click away
    /// behind the row's disclosure control.
    pub(in crate::app) fn render_settled_elicitation_row(
        &mut self,
        row: &TimelineRow,
        request: &ElicitationRequest,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let resolution = self.elicitation_resolution_for_request(request.id.as_str());
        let (action, status_label) = elicitation_resolution_status(request, resolution.as_ref());
        let status_color = match action {
            Some(ElicitationResolutionAction::Accept) => cx.theme().success,
            Some(ElicitationResolutionAction::Decline) => cx.theme().danger,
            _ => cx.theme().muted_foreground,
        };
        // The icon repeats what the status label already says; it is never the
        // only carrier of the outcome.
        let status_icon = match action {
            Some(ElicitationResolutionAction::Accept) => IconName::CircleCheck,
            Some(ElicitationResolutionAction::Decline) => IconName::CircleX,
            Some(ElicitationResolutionAction::Cancel) => IconName::Dash,
            None => IconName::Info,
        };
        let title = request
            .title
            .as_deref()
            .map(str::trim)
            .filter(|title| !title.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| locale::text("Input requested", "需要输入", "需要輸入").to_string());
        let question = request.message.trim().to_string();
        let description = request
            .description
            .as_deref()
            .map(str::trim)
            .filter(|description| !description.is_empty() && *description != question)
            .map(str::to_string);
        let answers = elicitation_answer_summaries(request, resolution.as_ref());
        let expanded = self
            .timeline_command_expansion
            .get(&row.id)
            .copied()
            .unwrap_or(false);
        let hover_key = motion::hover_key("elicitation-summary", &row.id);
        let background = hover_blend(
            &hover_key,
            cx.theme().transparent,
            cx.theme().muted.opacity(0.42),
        );
        let disclosure_label = if expanded {
            locale::text("Collapse input details", "收起输入详情", "收起輸入詳情")
        } else {
            locale::text("Expand input details", "展开输入详情", "展開輸入詳情")
        };
        let click_row_id = row.id.clone();
        let click_turn_id = row.turn_id.clone();
        let (click_session_id, click_child_session_id) = self.disclosure_click_session_target();
        let key_row_id = row.id.clone();
        let key_turn_id = row.turn_id.clone();
        let key_session_id = click_session_id.clone();
        let key_child_session_id = click_child_session_id.clone();

        let header = h_flex()
            .w_full()
            .min_w_0()
            .items_center()
            .gap_2()
            .text_sm()
            .child(
                Icon::new(status_icon)
                    .size(px(14.0))
                    .flex_none()
                    .text_color(status_color),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .font_medium()
                    .text_color(cx.theme().foreground)
                    .child(title),
            )
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .font_medium()
                    .text_color(status_color)
                    .child(status_label),
            )
            .child(
                Icon::new(if expanded {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .size(px(14.0))
                .flex_none()
                .text_color(cx.theme().muted_foreground),
            );

        // Closed: the question and the recorded answer stay readable in place.
        let preview = v_flex()
            .w_full()
            .min_w_0()
            .gap_1()
            .pl_5()
            .when(!question.is_empty(), |this| {
                this.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .truncate()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(question.clone()),
                )
            })
            .when(!answers.is_empty(), |this| {
                this.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .truncate()
                        .text_sm()
                        .text_color(cx.theme().foreground)
                        .child(elicitation_answer_preview_text(&answers)),
                )
            });

        // Open: the untruncated question plus one row per recorded answer.
        let details = v_flex()
            .w_full()
            .min_w_0()
            .gap_2()
            .pl_5()
            .when(!question.is_empty(), |this| {
                this.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .text_sm()
                        .line_height(gpui::relative(1.5))
                        .text_color(cx.theme().foreground)
                        .child(question.clone()),
                )
            })
            .when_some(description, |this, description| {
                this.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .text_xs()
                        .line_height(gpui::relative(1.5))
                        .text_color(cx.theme().muted_foreground)
                        .child(description),
                )
            })
            .when(!answers.is_empty(), |this| {
                this.child(
                    v_flex()
                        .w_full()
                        .min_w_0()
                        .gap_2()
                        .border_t_1()
                        .border_color(cx.theme().border.opacity(0.72))
                        .pt_2()
                        .children(answers.iter().map(|answer| {
                            // Field title above its value, mirroring the form
                            // the answer was filled in. A fixed label column
                            // would wrap the longer prompt-style titles this
                            // product sends.
                            v_flex()
                                .w_full()
                                .min_w_0()
                                .gap_1()
                                .child(
                                    div()
                                        .w_full()
                                        .min_w_0()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(answer.label.clone()),
                                )
                                .child(if answer.choices.is_empty() {
                                    div()
                                        .w_full()
                                        .min_w_0()
                                        .text_sm()
                                        .line_height(gpui::relative(1.5))
                                        .text_color(cx.theme().foreground)
                                        .child(answer.value.clone())
                                        .into_any_element()
                                } else {
                                    h_flex()
                                        .w_full()
                                        .min_w_0()
                                        .flex_wrap()
                                        .items_center()
                                        .gap_1()
                                        .children(answer.choices.iter().map(|choice| {
                                            Tag::color(ColorName::Neutral)
                                                .xsmall()
                                                .rounded_full()
                                                .child(choice.clone())
                                        }))
                                        .into_any_element()
                                })
                        })),
                )
            })
            .when(
                answers.is_empty() && action != Some(ElicitationResolutionAction::Accept),
                |this| {
                    this.child(
                        div()
                            .w_full()
                            .min_w_0()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(locale::text(
                                "No input was recorded",
                                "未记录任何输入",
                                "未記錄任何輸入",
                            )),
                    )
                },
            );

        let mut disclosure = v_flex()
            .id(SharedString::from(format!(
                "elicitation-summary:{}",
                row.id
            )))
            .w_full()
            .min_w_0()
            .gap_1()
            .rounded_md()
            .py_1()
            .focusable()
            .tab_stop(true)
            .role(Role::Button)
            .aria_label(disclosure_label)
            .aria_expanded(expanded)
            .tooltip(move |window, cx| Tooltip::new(disclosure_label).build(window, cx))
            .cursor_pointer()
            .bg(background)
            .on_hover(hover_listener(cx.entity_id(), hover_key))
            .focus_visible(|style| {
                style.shadow(vec![
                    BoxShadow::new(px(0.0), px(0.0), cx.theme().ring).spread_radius(px(1.0)),
                ])
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.run_timeline_disclosure_action(
                    click_session_id.as_ref(),
                    click_child_session_id.as_ref(),
                    cx,
                    |this, cx| {
                        this.toggle_elicitation_expansion(
                            click_row_id.clone(),
                            click_turn_id.clone(),
                            cx,
                        );
                    },
                );
            }))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "enter" || event.keystroke.key == "space" {
                    this.run_timeline_disclosure_action(
                        key_session_id.as_ref(),
                        key_child_session_id.as_ref(),
                        cx,
                        |this, cx| {
                            this.toggle_elicitation_expansion(
                                key_row_id.clone(),
                                key_turn_id.clone(),
                                cx,
                            );
                        },
                    );
                    cx.stop_propagation();
                }
            }))
            .child(header);
        if !expanded {
            disclosure = disclosure.child(preview);
        }

        v_flex()
            .id(row.id.clone())
            .w_full()
            .min_w_0()
            .gap_1()
            .child(disclosure)
            .when(expanded, |this| this.child(details))
            .into_any_element()
    }

    pub(in crate::app) fn render_permission_request_panel(
        &mut self,
        row: &TimelineRow,
        request: &vibex_core::PermissionRequest,
        embedded: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pending = permission_request_is_pending(row, request);
        let projection = permission_card_projection(request);
        let status_label = permission_request_status_label(request.status, pending);
        let status_color = match (pending, request.status) {
            (true, _) => cx.theme().warning,
            (false, vibex_core::PermissionRequestStatus::Approved) => cx.theme().success,
            (false, vibex_core::PermissionRequestStatus::Denied) => cx.theme().danger,
            (false, _) => cx.theme().muted_foreground,
        };
        let actions = pending.then(|| self.render_permission_response_actions(request, cx));

        if embedded {
            let message = if pending {
                permission_embedded_description(request.risk_category).to_string()
            } else {
                format!(
                    "{} · {status_label}",
                    permission_risk_label(request.risk_category)
                )
            };
            return v_flex()
                .id(format!("embedded-permission:{}", row.id))
                .w_full()
                .min_w_0()
                .flex_none()
                .gap_2()
                .border_t_1()
                .border_color(if pending {
                    cx.theme().warning.opacity(0.38)
                } else {
                    cx.theme().border.opacity(0.72)
                })
                .bg(if pending {
                    cx.theme()
                        .warning
                        .opacity(if cx.theme().is_dark() { 0.08 } else { 0.05 })
                } else {
                    cx.theme().muted.opacity(0.20)
                })
                .px_3()
                .py(px(10.0))
                .child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .items_center()
                        .gap_2()
                        .child(
                            Icon::default()
                                .path("icons/vibex/shield-alert.svg")
                                .size(px(15.0))
                                .flex_none()
                                .text_color(status_color),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .text_sm()
                                .font_medium()
                                .text_color(cx.theme().foreground)
                                .child(message),
                        ),
                )
                .when_some(actions, |this, actions| this.child(actions))
                .into_any_element();
        }

        let card_bg = theme::semantic_color("card", cx.theme().is_dark());
        let description = permission_request_display_title(request);
        v_flex()
            .id(row.id.clone())
            .w_full()
            .min_w_0()
            .flex_none()
            .overflow_hidden()
            .rounded_lg()
            .border_1()
            .border_color(if pending {
                cx.theme().warning.opacity(0.42)
            } else {
                cx.theme().border
            })
            .bg(card_bg.opacity(0.72))
            .text_sm()
            .line_height(gpui::relative(1.5))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap_2()
                    .border_b_1()
                    .border_color(cx.theme().border.opacity(0.72))
                    .bg(if pending {
                        cx.theme()
                            .warning
                            .opacity(if cx.theme().is_dark() { 0.08 } else { 0.05 })
                    } else {
                        cx.theme().muted.opacity(0.28)
                    })
                    .px_3()
                    .py_2()
                    .child(
                        Icon::default()
                            .path("icons/vibex/shield-alert.svg")
                            .size(px(15.0))
                            .flex_none()
                            .text_color(status_color),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .font_medium()
                            .text_color(cx.theme().foreground)
                            .child(permission_risk_label(request.risk_category)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .font_medium()
                            .text_color(status_color)
                            .child(status_label),
                    ),
            )
            .child(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_2()
                    .px_3()
                    .py_3()
                    // A plan or a long command can be the whole title, and
                    // every box below is bounded too, so the answer buttons
                    // stay on screen however much the Agent sends.
                    .child(
                        div()
                            .min_w_0()
                            .max_h(px(160.0))
                            .overflow_y_lazy_scrollbar(format!("permission-title:{}", row.id))
                            .scroll_gutter()
                            .text_sm()
                            .font_medium()
                            .text_color(cx.theme().foreground)
                            .child(description),
                    )
                    .when_some(projection.action, |this, action| {
                        this.child(self.render_process_detail_value(
                            format!("permission-action:{}", row.id),
                            action,
                            cx,
                        ))
                    })
                    .when_some(projection.diff, |this, diff| {
                        this.child(render_permission_diff(
                            format!("permission-diff:{}", row.id),
                            &diff,
                            cx,
                        ))
                    })
                    .when(!projection.details.is_empty(), |this| {
                        this.child(
                            v_flex()
                                .min_w_0()
                                .max_h(px(200.0))
                                .overflow_y_lazy_scrollbar(format!("permission-details:{}", row.id))
                                .scroll_gutter()
                                .gap(px(6.0))
                                .text_color(cx.theme().muted_foreground)
                                .children(projection.details.iter().map(|(label, value)| {
                                    h_flex()
                                        .min_w_0()
                                        .items_start()
                                        .gap_2()
                                        .child(
                                            div()
                                                .w(px(88.0))
                                                .flex_none()
                                                .text_xs()
                                                .child(permission_detail_label(label)),
                                        )
                                        .child(
                                            div()
                                                .min_w_0()
                                                .flex_1()
                                                .text_xs()
                                                .text_color(cx.theme().foreground.opacity(0.82))
                                                .child(permission_detail_value(value)),
                                        )
                                })),
                        )
                    })
                    .when_some(actions, |this, actions| {
                        this.child(
                            div()
                                .w_full()
                                .mt_1()
                                .border_t_1()
                                .border_color(cx.theme().border.opacity(0.72))
                                .pt_3()
                                .child(actions),
                        )
                    }),
            )
            .into_any_element()
    }

    pub(in crate::app) fn render_permission_response_actions(
        &mut self,
        request: &vibex_core::PermissionRequest,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let request_id = request.id.as_str().to_string();
        // The card is drawn while its own session owns the live view, so the
        // request's session is captured here rather than read back when the
        // button is pressed — a group pane may have moved the selection on.
        let resolve_session_id = self.timeline.session_id.clone();
        let options = if request.response_options.is_empty() {
            request
                .allowed_responses
                .iter()
                .map(|response| {
                    (
                        None,
                        permission_response_label(*response).to_string(),
                        *response,
                    )
                })
                .collect::<Vec<_>>()
        } else {
            request
                .response_options
                .iter()
                .map(|option| {
                    (
                        Some(option.option_id.clone()),
                        option.label.clone(),
                        option.response,
                    )
                })
                .collect::<Vec<_>>()
        };
        h_flex()
            .w_full()
            .min_w_0()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap_2()
            .children(options.into_iter().enumerate().map(
                |(index, (option_id, label, response))| {
                    let resolve_id = request_id.clone();
                    let resolve_session_id = resolve_session_id.clone();
                    // A key is shown only on the button it answers exactly:
                    // with two options of a kind, `Y` names neither.
                    let keycap = match response {
                        PermissionResponseKind::Approve => Some("Y"),
                        PermissionResponseKind::Deny => Some("N"),
                        PermissionResponseKind::AlwaysAllowForSession => None,
                    }
                    .filter(|_| {
                        bare_key_permission_option(&request.response_options, response)
                            == Some(option_id.clone())
                    });
                    let display_label = match keycap {
                        Some(key) => format!("{label} [{key}]"),
                        None => label.clone(),
                    };
                    let button =
                        Button::new(format!("permission-response:{request_id}:{index}:{label}"))
                            .small()
                            .label(display_label)
                            .disabled(self.agent_action_pending)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let Some(session_id) = resolve_session_id.clone() else {
                                    return;
                                };
                                this.resolve_permission(
                                    session_id,
                                    resolve_id.clone(),
                                    response,
                                    option_id.clone(),
                                    cx,
                                )
                            }));
                    match response {
                        PermissionResponseKind::Approve => button.primary().icon(IconName::Check),
                        PermissionResponseKind::Deny => button.danger().icon(IconName::Close),
                        PermissionResponseKind::AlwaysAllowForSession => button
                            .with_variant(gpui_component::button::ButtonVariant::Secondary)
                            .icon(IconName::Check),
                    }
                },
            ))
            .into_any_element()
    }

    /// Docked pending-approval card pinned directly above the composer input
    /// so the user can review and approve (`Y`) / deny (`N`) without hunting
    /// up the timeline.
    pub(in crate::app) fn render_docked_pending_approval(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (session_id, request) = self.active_pending_permission_request()?;
        if self.permission_alert_is_dismissed(Some(&session_id)) {
            return None;
        }
        let summary = request.details.first().map(|detail| {
            if detail.label.trim().is_empty() {
                detail.value.trim().to_string()
            } else {
                format!("{}: {}", detail.label.trim(), detail.value.trim())
            }
        });
        let title = if request.title.trim().is_empty() {
            locale::text(
                "Permission waiting for review",
                "权限等待审核",
                "權限等待審核",
            )
            .to_string()
        } else {
            request.title.clone()
        };
        let actions = self.render_permission_response_actions(&request, cx);

        Some(
            v_flex()
                .id("composer-docked-permission-approval")
                .w_full()
                .min_w_0()
                .mb_2()
                .gap_2()
                .rounded_lg()
                .border_1()
                .border_color(cx.theme().warning.opacity(0.55))
                .bg(cx.theme().warning.opacity(0.09))
                .px_3()
                .py_2p5()
                .child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .items_start()
                        .justify_between()
                        .gap_2()
                        .child(
                            h_flex()
                                .min_w_0()
                                .flex_1()
                                .items_start()
                                .gap_2()
                                .child(
                                    Icon::default()
                                        .path("icons/vibex/shield-alert.svg")
                                        .size(px(16.0))
                                        .text_color(cx.theme().warning),
                                )
                                .child(
                                    v_flex()
                                        .min_w_0()
                                        .flex_1()
                                        .gap_0p5()
                                        .child(
                                            div()
                                                .truncate()
                                                .text_sm()
                                                .font_semibold()
                                                .text_color(cx.theme().foreground)
                                                .child(title),
                                        )
                                        .when_some(summary, |col, summary| {
                                            col.child(
                                                div()
                                                    .truncate()
                                                    .text_xs()
                                                    .font_family(
                                                        cx.theme().mono_font_family.clone(),
                                                    )
                                                    .text_color(cx.theme().muted_foreground)
                                                    .child(summary),
                                            )
                                        }),
                                ),
                        )
                        .child(
                            Button::new("composer-docked-permission-jump")
                                .xsmall()
                                .ghost()
                                .label(locale::text("View in timeline", "定位卡片", "定位卡片"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.reveal_pending_permission_card(cx);
                                })),
                        ),
                )
                .child(actions)
                .into_any_element(),
        )
    }

    fn render_user_message_artifact_pin_card(
        &self,
        row_id: &str,
        batch: vibex_ui::ParsedArtifactPinBatch,
        body_max_width: Option<f32>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rev_label = match batch.to_revision {
            Some(next) => format!("v{} → v{next}", batch.from_revision),
            None => format!("v{}", batch.from_revision),
        };
        let surface_id = batch.surface_id.clone();
        let pin_count = batch.pins.len();

        let mut pin_rows = v_flex().w_full().min_w_0().gap_1p5();
        for (idx, pin) in batch.pins.iter().enumerate() {
            pin_rows = pin_rows.child(
                h_flex()
                    .id(ElementId::Name(
                        format!("user-msg-artifact-pin:{row_id}:{idx}").into(),
                    ))
                    .w_full()
                    .min_w_0()
                    .items_start()
                    .gap_2()
                    .px_2p5()
                    .py_1p5()
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(cx.theme().border.opacity(0.55))
                    .bg(cx.theme().background.opacity(if cx.theme().is_dark() {
                        0.45
                    } else {
                        0.78
                    }))
                    .child(
                        div()
                            .flex_none()
                            .mt(px(1.0))
                            .size(px(18.0))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(cx.theme().primary)
                            .text_color(cx.theme().primary_foreground)
                            .text_size(px(10.5))
                            .font_semibold()
                            .child(pin.number.to_string()),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .whitespace_normal()
                            .text_sm()
                            .line_height(relative(1.45))
                            .text_color(cx.theme().foreground)
                            .child(pin.comment.clone()),
                    )
                    .when(!pin.location.is_empty(), |this| {
                        this.child(
                            div()
                                .flex_none()
                                .mt(px(2.0))
                                .px_1p5()
                                .py(px(1.0))
                                .rounded(px(5.0))
                                .bg(cx.theme().secondary.opacity(0.75))
                                .text_size(px(10.5))
                                .text_color(cx.theme().muted_foreground)
                                .child(pin.location.clone()),
                        )
                    }),
            );
        }

        v_flex()
            .id(ElementId::Name(
                format!("user-msg-artifact-review-card:{row_id}").into(),
            ))
            .min_w(px(260.0))
            .max_w_full()
            .when_some(body_max_width, |this, width| this.max_w(px(width)))
            .gap_2()
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        h_flex()
                            .min_w_0()
                            .flex_1()
                            .items_center()
                            .gap_1p5()
                            .child(
                                Icon::default()
                                    .path("icons/vibex/pin-filled.svg")
                                    .size(px(14.0))
                                    .flex_none()
                                    .text_color(cx.theme().primary),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_sm()
                                    .font_semibold()
                                    .text_color(cx.theme().foreground)
                                    .child(batch.title),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .px_1p5()
                                    .py(px(1.0))
                                    .rounded_full()
                                    .bg(cx.theme().primary.opacity(0.14))
                                    .text_size(px(10.5))
                                    .font_medium()
                                    .text_color(cx.theme().primary)
                                    .child(rev_label),
                            ),
                    )
                    .child(
                        Button::new(format!("user-msg-artifact-jump:{row_id}"))
                            .xsmall()
                            .ghost()
                            .compact()
                            .px_1p5()
                            .label(locale::text("View", "定位卡片", "定位卡片"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.reveal_ui_surface_in_timeline(&surface_id, cx);
                            })),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!(
                        "{} · {pin_count}",
                        locale::text(
                            "Spatial review annotations",
                            "画面图钉改稿批注",
                            "畫面圖釘改稿批註",
                        )
                    )),
            )
            .child(pin_rows)
            .when_some(batch.trailing_note, |this, note| {
                this.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .pt_1()
                        .whitespace_normal()
                        .text_sm()
                        .line_height(relative(1.45))
                        .text_color(cx.theme().foreground)
                        .child(note),
                )
            })
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn render_user_message_inline_content(
        &mut self,
        row: &TimelineRow,
        text: String,
        mentions: &[VibexUseMention],
        search_highlight: Option<SessionSearchHighlight>,
        body_max_width: Option<f32>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(batch) = vibex_ui::parse_artifact_pin_batch_prompt(&text) {
            return self.render_user_message_artifact_pin_card(&row.id, batch, body_max_width, cx);
        }
        let id = format!("user-message-text:{}", row.id);
        let known = self.known_inline_entities();
        let has_inline_tokens = !mentions.is_empty()
            || !vibex_ui::inline_token::scan_inline_tokens(
                &text,
                mentions,
                &known,
                vibex_ui::inline_token::InlineScanOptions::USER_MESSAGE,
            )
            .is_empty();
        let (has_attachments, inline_doc) = {
            let (attachments, _, _, _) = self.resolve_user_message_row_metadata(row);
            if attachments.is_empty() && !has_inline_tokens {
                (false, None)
            } else {
                let workspace_root = self
                    .view_session()
                    .map(|session| session.workspace_root.as_str());
                (
                    !attachments.is_empty(),
                    Some(user_message_inline_document_with_mentions(
                        &text,
                        attachments,
                        mentions,
                        &known,
                        self.resolved_locale(),
                        workspace_root,
                    )),
                )
            }
        };
        let Some((source, attachment_actions, attachment_kinds)) = inline_doc else {
            let _ = has_attachments;
            return self.render_user_message_text(id, text, search_highlight, body_max_width, cx);
        };
        let row_locator = self.user_message_row_attachment_locator(row);
        let source: Arc<str> = Arc::from(source);
        let state = self.markdown_text_state(&id, &source, search_highlight.as_ref(), false, cx);
        let view = cx.entity().downgrade();
        let attachment_view = view.clone();
        let plugin_actions = attachment_actions.clone();
        let plugin_locator = row_locator.clone();
        let on_attachment_activate: inline_tokens::InlineAttachmentActivate =
            Arc::new(move |key, window, cx| {
                let Some(action) = plugin_actions.get(&key).cloned() else {
                    return;
                };
                let _ = attachment_view.update(cx, |this, cx| match action {
                    UserMessageAttachmentAction::PreviewImage(attachment) => {
                        if let Some(attachment) = this.resolve_user_message_image_preview_target(
                            Some(&plugin_locator),
                            attachment,
                        ) {
                            this.open_message_attachment_preview(attachment, window, cx)
                        }
                    }
                    UserMessageAttachmentAction::PreviewPastedText(attachment) => {
                        if let Some(attachment) = this.resolve_user_message_image_preview_target(
                            Some(&plugin_locator),
                            attachment,
                        ) {
                            this.open_message_pasted_text_preview(attachment, Some(window), cx)
                        }
                    }
                    UserMessageAttachmentAction::OpenFile(path) => {
                        this.open_code_file(path, window, cx)
                    }
                    UserMessageAttachmentAction::RevealUiSurface(surface_id) => {
                        this.reveal_ui_surface_in_timeline(&surface_id, cx)
                    }
                });
            });
        let has_pasted_text_attachment = attachment_actions
            .values()
            .any(|action| matches!(action, UserMessageAttachmentAction::PreviewPastedText(_)));
        let mut token_plugin = self.inline_token_markdown_plugin(
            view.clone(),
            attachment_kinds,
            Some(on_attachment_activate),
            cx,
        );
        if has_pasted_text_attachment {
            let hover_view = view.clone();
            let hover_actions = attachment_actions.clone();
            let hover_locator = row_locator.clone();
            let hover_locale = self.resolved_locale();
            let hover_row_id = row.id.clone();
            token_plugin = token_plugin.with_attachment_hover(Arc::new(
                move |key, hover_state, _, cx| {
                    let Some(UserMessageAttachmentAction::PreviewPastedText(target)) =
                        hover_actions.get(&key).cloned()
                    else {
                        return None;
                    };
                    let (label, snippet) = hover_view
                        .update(cx, |this, _| {
                            let attachment = this.resolve_user_message_image_preview_target(
                                Some(&hover_locator),
                                target.clone(),
                            )?;
                            let label = attachment.display_label().to_string();
                            let snippet = this
                                .pasted_text_preview_cache
                                .get_or_load_attachment(&attachment);
                            Some((label, snippet))
                        })
                        .ok()
                        .flatten()?;
                    let copy_view = hover_view.clone();
                    let copy_locator = hover_locator.clone();
                    let copy_target = target.clone();
                    let open_view = hover_view.clone();
                    let open_locator = hover_locator.clone();
                    let open_target = target;
                    let card_id = format!("inline-paste:{hover_row_id}:{key}");
                    Some(
                        crate::pasted_text_preview::render_pasted_text_hover_card_content(
                            &card_id,
                            &label,
                            snippet.as_ref(),
                            hover_state,
                            hover_locale,
                            Arc::new(move |_, cx| {
                                let _ = copy_view.update(cx, |this, cx| {
                                    if let Some(attachment) = this
                                        .resolve_user_message_image_preview_target(
                                            Some(&copy_locator),
                                            copy_target.clone(),
                                        )
                                    {
                                        crate::pasted_text_preview::copy_pasted_text_attachment_to_clipboard(
                                            &attachment,
                                            cx,
                                        );
                                    }
                                });
                            }),
                            Arc::new(move |window, cx| {
                                let _ = open_view.update(cx, |this, cx| {
                                    if let Some(attachment) = this
                                        .resolve_user_message_image_preview_target(
                                            Some(&open_locator),
                                            open_target.clone(),
                                        )
                                    {
                                        this.open_message_pasted_text_preview(
                                            attachment,
                                            Some(window),
                                            cx,
                                        );
                                    }
                                });
                            }),
                            cx,
                        ),
                    )
                },
            ));
        }
        let parser_revision = token_plugin.parser_revision();
        let link_view = view;
        let underlines = self.render_surface_translation_underlines(&id, &state, cx);
        let text_view = markdown_text_view(
            &state,
            MarkdownPresentation::Agent,
            cx,
            move |url, _, window, cx| {
                if let Some(action) = attachment_actions.get(url.as_ref()).cloned() {
                    let _ = link_view.update(cx, |this, cx| match action {
                        UserMessageAttachmentAction::PreviewImage(attachment) => {
                            if let Some(attachment) = this
                                .resolve_user_message_image_preview_target(
                                    Some(&row_locator),
                                    attachment,
                                )
                            {
                                this.open_message_attachment_preview(attachment, window, cx)
                            }
                        }
                        UserMessageAttachmentAction::PreviewPastedText(attachment) => {
                            if let Some(attachment) = this
                                .resolve_user_message_image_preview_target(
                                    Some(&row_locator),
                                    attachment,
                                )
                            {
                                this.open_message_pasted_text_preview(attachment, Some(window), cx)
                            }
                        }
                        UserMessageAttachmentAction::OpenFile(path) => {
                            this.open_code_file(path, window, cx)
                        }
                        UserMessageAttachmentAction::RevealUiSurface(surface_id) => {
                            this.reveal_ui_surface_in_timeline(&surface_id, cx)
                        }
                    });
                    return;
                }
                let _ =
                    link_view.update(cx, |this, cx| this.open_markdown_link(url, "", window, cx));
            },
        )
        .markdown_extensions(
            MarkdownExtensions::default()
                .plugin(token_plugin)
                .parser_revision(parser_revision),
        )
        .w_auto()
        .min_w_0()
        .max_w_full()
        .when_some(body_max_width, |this, width| this.max_w(px(width)))
        .whitespace_normal();
        if let Some(underlines) = underlines {
            div()
                .relative()
                .w_auto()
                .min_w_0()
                .max_w_full()
                .child(text_view)
                .child(underlines)
                .into_any_element()
        } else {
            text_view.into_any_element()
        }
    }

    /// Render a user message body: its text exactly as written.
    ///
    /// The body is user-authored, so it is escaped and read literally; the
    /// find bar still highlights its hits through the retained text view.
    pub(in crate::app) fn render_user_message_text(
        &mut self,
        id: String,
        value: String,
        search_highlight: Option<SessionSearchHighlight>,
        body_max_width: Option<f32>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let source: Arc<str> = Arc::from(escape_markdown_literal(&value));
        let state = self.markdown_text_state(&id, &source, search_highlight.as_ref(), false, cx);
        let body = user_message_text_body(&state, body_max_width, cx);
        if let Some(underlines) = self.render_surface_translation_underlines(&id, &state, cx) {
            div()
                .relative()
                .w_auto()
                .min_w_0()
                .max_w_full()
                .child(body)
                .child(underlines)
                .into_any_element()
        } else {
            body
        }
    }

    pub(in crate::app) fn render_composer_suggestions(
        &mut self,
        target: ComposerTarget,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let target_visible = match target {
            ComposerTarget::Session => {
                !self.new_session_open
                    && self.ui_state.workbench.active_tab == "agent"
                    && self.view_session_id.is_some()
                    && !self.composer_terminal_mode
            }
            ComposerTarget::NewSession => self.new_session_open,
        };
        if !target_visible {
            return Empty.into_any_element();
        }
        let Some(context) = self
            .composer_suggestions
            .context
            .as_ref()
            .filter(|context| context.target == target)
            .cloned()
        else {
            return Empty.into_any_element();
        };
        let Some(surface_bounds) = (match target {
            ComposerTarget::Session => self.composer_geometry.surface_bounds,
            ComposerTarget::NewSession => self.new_session_composer_geometry.surface_bounds,
        }) else {
            return Empty.into_any_element();
        };
        let viewport = window.viewport_size();
        let viewport_width = f32::from(viewport.width);
        let viewport_height = f32::from(viewport.height);
        let caret_line = match target {
            ComposerTarget::Session => self
                .composer_input
                .as_ref()
                .and_then(|input| composer_caret_line(input, cx)),
            ComposerTarget::NewSession => composer_caret_line(&self.new_session_input, cx),
        };
        let viewport_menu_width =
            (viewport_width - COMPOSER_SUGGESTION_MENU_HORIZONTAL_MARGIN * 2.0).max(1.0);
        let menu_width = f32::from(surface_bounds.size.width)
            .min(viewport_menu_width)
            .max(1.0);
        let max_left = (viewport_width - menu_width - COMPOSER_SUGGESTION_MENU_HORIZONTAL_MARGIN)
            .max(COMPOSER_SUGGESTION_MENU_HORIZONTAL_MARGIN);
        let menu_left = f32::from(surface_bounds.origin.x)
            .clamp(COMPOSER_SUGGESTION_MENU_HORIZONTAL_MARGIN, max_left);
        let tabs = ComposerSuggestionTab::tabs(context.request.trigger);
        let tabs_available = tabs.len() > 1;
        let active_tab = self.active_suggestion_tab();
        // The phrase tab is the only one whose rows carry wrapped content, so
        // both the row height and the menu's estimate follow the tab.
        let phrase_layout = tabs_available && active_tab == ComposerSuggestionTab::Phrases;
        let tab_footer_height = if phrase_layout {
            COMPOSER_SUGGESTION_MENU_FOOTER_HEIGHT
        } else {
            0.0
        };
        // Cloned once per render: the row builders below need an owned entry
        // anyway, and this keeps the list borrow out of the element closures.
        let visible_entries = self.visible_suggestions().to_vec();
        let visible_row_count = visible_entries.len().min(10);
        let menu_placement = composer_suggestion_menu_placement(
            surface_bounds,
            caret_line,
            viewport_height,
            visible_row_count,
            composer_suggestion_row_height(phrase_layout),
            tab_footer_height,
        );
        let list_max_height = (menu_placement.max_height
            - COMPOSER_SUGGESTION_MENU_HEADER_HEIGHT
            - tab_footer_height)
            .max(1.0);
        // The list must own a definite height, not just a maximum: the menu is
        // content-sized, and a scroll area under an auto-height parent grows
        // to its content, so the wheel has nothing to scroll and the rows are
        // merely clipped by the shell.
        let list_row_count = visible_entries.len().min(COMPOSER_SUGGESTION_MAX_ROWS);
        let list_content_height = if list_row_count == 0 {
            COMPOSER_SUGGESTION_MENU_EMPTY_HEIGHT - COMPOSER_SUGGESTION_MENU_HEADER_HEIGHT
        } else {
            COMPOSER_SUGGESTION_MENU_VERTICAL_PADDING
                + composer_suggestion_row_height(phrase_layout) * list_row_count as f32
        };
        let list_height = list_content_height.min(list_max_height).max(1.0);
        let (menu_title, menu_icon, trigger_symbol) = match context.request.trigger {
            Some(AgentCommandTrigger::Slash) => (
                locale::text("Commands", "命令", "命令"),
                IconName::SquareTerminal,
                "/",
            ),
            Some(AgentCommandTrigger::Dollar) => (
                locale::text("Skills", "Skill", "Skill"),
                IconName::BookOpen,
                "$",
            ),
            Some(AgentCommandTrigger::Mention) => (
                // Reached only if the file and delegation tabs are ever joined
                // into one panel again; the tabs carry these names otherwise.
                locale::text("Workspace files", "工作区文件", "工作區檔案"),
                IconName::File,
                "@",
            ),
            None => (
                locale::text("Suggestions", "建议", "建議"),
                IconName::Search,
                "",
            ),
        };

        let suggestion_session_id = (target == ComposerTarget::Session)
            .then(|| self.view_session_id.clone())
            .flatten();
        let rows = visible_entries
            .iter()
            .take(COMPOSER_SUGGESTION_MAX_ROWS)
            .cloned()
            .enumerate()
            .map(|(index, entry)| {
                let selected = self.composer_suggestions.selection.selected_index == Some(index);
                let selected_entry = entry.clone();
                let hover_session_id = suggestion_session_id.clone();
                let click_session_id = suggestion_session_id.clone();
                let agent_identity = self.composer_suggestion_agent_identity(&entry);
                let agent_row = target == ComposerTarget::Session
                    && active_tab == ComposerSuggestionTab::Delegation
                    && composer_suggestion_is_agent(&entry);
                // The row offers the two halves of the choice and nothing else.
                // Picking the Agent already puts the caret on its chip, which is
                // what turns the composer's own controls into that
                // collaborator's; a pencil beside the row repeated that gesture
                // and, worse, implied the row was where the configuration lived.
                let trailing = agent_row.then(|| {
                    h_flex()
                        .flex_none()
                        .items_center()
                        .gap_1()
                        .child(self.composer_delegation_action_control(
                            target,
                            &entry,
                            selected,
                            self.composer_suggestions.delegation_action,
                            cx,
                        ))
                        .into_any_element()
                });
                let body_choice = if agent_row && selected {
                    self.composer_suggestions.delegation_action
                } else {
                    ComposerDelegationAction::Reference
                };
                composer_suggestion_row(
                    target,
                    &entry,
                    selected,
                    phrase_layout,
                    agent_identity.as_deref(),
                    trailing,
                    cx.theme(),
                )
                .on_mouse_down(MouseButton::Left, |_, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                })
                .on_mouse_move(cx.listener(move |this, _, _, cx| {
                    if target == ComposerTarget::Session {
                        this.with_session_view_for_render(hover_session_id.as_ref(), |this| {
                            this.hover_composer_suggestion(target, index, cx)
                        });
                    } else {
                        this.hover_composer_suggestion(target, index, cx)
                    }
                }))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if target == ComposerTarget::Session {
                        this.with_session_view_for_render(click_session_id.as_ref(), |this| {
                            this.apply_suggestion(
                                target,
                                selected_entry.clone(),
                                body_choice,
                                window,
                                cx,
                            )
                        });
                    } else {
                        this.apply_suggestion(
                            target,
                            selected_entry.clone(),
                            body_choice,
                            window,
                            cx,
                        )
                    }
                }))
                .into_any_element()
            })
            .collect::<Vec<_>>();

        let menu_header = if tabs_available {
            h_flex()
                .w_full()
                .h(px(COMPOSER_SUGGESTION_MENU_HEADER_HEIGHT))
                .flex_none()
                .items_center()
                .justify_between()
                .border_b_1()
                .border_color(cx.theme().border.opacity(0.72))
                .px_3()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(self.composer_suggestion_tab_bar(target, tabs, active_tab, cx))
                .child(
                    div()
                        .flex_none()
                        .font_family(cx.theme().mono_font_family.clone())
                        .child(trigger_symbol),
                )
        } else {
            h_flex()
                .w_full()
                .h(px(COMPOSER_SUGGESTION_MENU_HEADER_HEIGHT))
                .flex_none()
                .items_center()
                .justify_between()
                .border_b_1()
                .border_color(cx.theme().border.opacity(0.72))
                .px_3()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(
                    h_flex()
                        .min_w_0()
                        .items_center()
                        .gap_2()
                        .child(Icon::new(menu_icon).small())
                        .child(div().truncate().font_medium().child(menu_title)),
                )
                .child(
                    div()
                        .flex_none()
                        .font_family(cx.theme().mono_font_family.clone())
                        .child(trigger_symbol),
                )
        };

        let empty_state = visible_entries.is_empty().then(|| {
            let query_is_empty = context
                .request
                .query
                .as_deref()
                .is_none_or(|query| query.trim().is_empty());
            let message = if self.composer_suggestions.loading {
                locale::text("Loading...", "加载中...", "載入中...")
            } else if active_tab == ComposerSuggestionTab::Phrases && query_is_empty {
                locale::text("No quick phrases yet", "还没有快捷短语", "還沒有快捷短語")
            } else if active_tab == ComposerSuggestionTab::Sessions && query_is_empty {
                locale::text(
                    "No conversations to reference yet",
                    "还没有可引用的会话",
                    "還沒有可引用的會話",
                )
            } else {
                locale::text("No matches", "没有匹配项", "沒有符合項目")
            };
            div()
                .h(px(COMPOSER_SUGGESTION_MENU_EMPTY_HEIGHT
                    - COMPOSER_SUGGESTION_MENU_HEADER_HEIGHT
                    - COMPOSER_SUGGESTION_MENU_VERTICAL_PADDING))
                .flex()
                .items_center()
                .px_3()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(message)
                .into_any_element()
        });
        let scroll_content = composer_suggestion_scroll(
            format!("composer-command-menu-scroll:{}", target.id()),
            &self.composer_suggestions.scroll,
            list_height,
            rows,
            empty_state,
        );

        // A quick phrase is an editable object, so its tab carries the one
        // action that changes the list itself. The command tabs have no such
        // object: their entries are configured by the Agents that provide them.
        let quick_phrase_footer = (tabs_available && active_tab == ComposerSuggestionTab::Phrases)
            .then(|| {
                h_flex()
                    .w_full()
                    .h(px(COMPOSER_SUGGESTION_MENU_FOOTER_HEIGHT))
                    .flex_none()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .border_t_1()
                    .border_color(cx.theme().border.opacity(0.72))
                    .px_3()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(locale::text(
                                "Reusable prompts, ordered by use",
                                "来自可复用提示词，按使用频率排序",
                                "來自可重用提示詞，依使用頻率排序",
                            )),
                    )
                    .child(
                        Button::new(format!("composer-quick-phrase-manage:{}", target.id()))
                            .ghost()
                            .small()
                            .label(locale::text(
                                "Manage quick phrases",
                                "管理快捷短语",
                                "管理快捷短語",
                            ))
                            .tooltip(locale::text(
                                "Open Prompts in Config Center",
                                "在配置中心打开提示词",
                                "在配置中心開啟提示詞",
                            ))
                            .on_click(
                                cx.listener(|this, _, _, cx| this.open_quick_phrase_management(cx)),
                            ),
                    )
                    .into_any_element()
            });

        // Quick opacity pop on mount; stays mounted while typing so the fade
        // does not replay per keystroke.
        let menu = v_flex()
            .id(format!("composer-command-menu:{}", target.id()))
            .role(Role::ListBox)
            .aria_label("Composer commands")
            .absolute()
            .left(px(menu_left))
            .w(px(menu_width))
            .max_h(px(menu_placement.max_height))
            .occlude()
            .overflow_hidden()
            .rounded(px(12.0))
            .border_1()
            .border_color(theme::popover_border_color(cx.theme()))
            .bg(cx.theme().popover)
            .shadow_xl()
            .child(menu_header)
            .child(scroll_content)
            .when_some(quick_phrase_footer, |this, footer| this.child(footer));
        let menu = match menu_placement.anchor {
            ComposerSuggestionMenuAnchor::AboveSurface { bottom_offset }
            | ComposerSuggestionMenuAnchor::AboveCaret { bottom_offset } => {
                menu.bottom(px(bottom_offset))
            }
            ComposerSuggestionMenuAnchor::BelowAnchor { top_offset } => menu.top(px(top_offset)),
        };
        motion::fade_quick("composer-command-menu-enter", menu).into_any_element()
    }

    /// Header tab bar of the `/` popup.
    ///
    /// Renders the suggestion popup's header tabs with a sliding segmented
    /// indicator while preventing mouse-down from stealing composer focus.
    pub(in crate::app) fn composer_suggestion_tab_bar(
        &mut self,
        target: ComposerTarget,
        tabs: &'static [ComposerSuggestionTab],
        active_tab: ComposerSuggestionTab,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected_index = tabs.iter().position(|tab| *tab == active_tab).unwrap_or(0);
        let tab_session_id = (target == ComposerTarget::Session)
            .then(|| self.view_session_id.clone())
            .flatten();

        TabBar::new(format!("composer-suggestion-tabs:{}", target.id()))
            .segmented()
            .small()
            .selected_index(selected_index)
            .on_click(cx.listener(move |this, index: &usize, _, cx| {
                if let Some(&tab) = tabs.get(*index) {
                    if target == ComposerTarget::Session {
                        this.with_session_view_for_render(tab_session_id.as_ref(), |this| {
                            this.select_composer_suggestion_tab(target, tab, cx);
                        });
                    } else {
                        this.select_composer_suggestion_tab(target, tab, cx);
                    }
                }
            }))
            .children(tabs.iter().map(|&tab| {
                let label = match tab {
                    ComposerSuggestionTab::Commands => locale::text("Commands", "命令", "命令"),
                    ComposerSuggestionTab::Phrases => {
                        locale::text("Quick phrases", "快捷短语", "快捷短語")
                    }
                    ComposerSuggestionTab::Files => {
                        locale::text("Workspace files", "工作区文件", "工作區檔案")
                    }
                    ComposerSuggestionTab::Delegation => {
                        locale::text("Agent delegation", "Agent 委派", "Agent 委派")
                    }
                    ComposerSuggestionTab::Sessions => {
                        locale::text("Referenced conversations", "引用会话", "引用會話")
                    }
                };
                let debug_id = format!("composer-suggestion-tab:{}:{}", target.id(), tab.id());
                Tab::new()
                    .label(label)
                    .aria_label(label)
                    .debug_selector(move || debug_id.clone())
                    .on_mouse_down(MouseButton::Left, |_, window, cx| {
                        window.prevent_default();
                        cx.stop_propagation();
                    })
            }))
            .into_any_element()
    }

    /// Switches the popup to `tab` from a click on its header.
    pub(in crate::app) fn select_composer_suggestion_tab(
        &mut self,
        target: ComposerTarget,
        tab: ComposerSuggestionTab,
        cx: &mut Context<Self>,
    ) {
        if !self.composer_suggestion_tabs_available(target) || self.active_suggestion_tab() == tab {
            return;
        }
        self.composer_suggestions.tab = tab;
        self.reseat_suggestion_selection(true);
        cx.notify();
    }

    /// Opens the Config Center on the Prompt card that owns quick phrases.
    pub(in crate::app) fn open_quick_phrase_management(&mut self, cx: &mut Context<Self>) {
        self.clear_suggestions();
        self.open_management(cx);
        self.management_view.update(cx, |management, cx| {
            management.select_section(
                vibex_desktop_model::ManagementSection::PromptsHooks,
                false,
                cx,
            );
        });
    }

    pub(in crate::app) fn render_composer_collaboration(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let session_id = self.view_session_id.as_ref()?;
        let collaborations = active_collaborations(&self.timeline.items);
        let latest = collaborations.last()?;
        let expansion_key = format!("composer-collaboration:{}", session_id);
        let expanded = self
            .timeline_command_expansion
            .get(&expansion_key)
            .copied()
            .unwrap_or(false);
        let title = if collaborations.len() == 1 {
            latest
                .agent_label
                .clone()
                .unwrap_or_else(|| latest.action.clone())
        } else {
            format!(
                "{} · {}",
                locale::text("Background work", "后台工作", "背景工作"),
                collaborations.len()
            )
        };
        let summary = if collaborations.len() == 1 {
            latest.summary.clone()
        } else {
            latest
                .agent_label
                .clone()
                .map(|agent| format!("{agent}: {}", latest.summary))
                .unwrap_or_else(|| latest.summary.clone())
        };
        let rows = collaborations
            .iter()
            .enumerate()
            .map(|(index, collaboration)| {
                let label = collaboration
                    .agent_label
                    .clone()
                    .unwrap_or_else(|| collaboration.action.clone());
                h_flex()
                    .id(SharedString::from(format!(
                        "composer-collaboration-row-{index}"
                    )))
                    .w_full()
                    .min_w_0()
                    .items_start()
                    .gap_2()
                    .py_1()
                    .child(
                        ProgressCircle::new(format!(
                            "composer-collaboration-progress-{}",
                            collaboration.sequence
                        ))
                        .size(px(16.0)),
                    )
                    .child(
                        v_flex()
                            .min_w_0()
                            .flex_1()
                            .gap_1()
                            .child(
                                h_flex()
                                    .min_w_0()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .min_w_0()
                                            .flex_1()
                                            .truncate()
                                            .font_medium()
                                            .child(label),
                                    )
                                    .child(
                                        div()
                                            .flex_none()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(if collaboration.started_at_ms > 0 {
                                                format!(
                                                    "{} · {}",
                                                    agent_activity_status_label(
                                                        collaboration.status,
                                                    ),
                                                    format_compact_duration(
                                                        collaboration.started_at_ms,
                                                        None,
                                                    )
                                                )
                                            } else {
                                                agent_activity_status_label(collaboration.status)
                                                    .to_string()
                                            }),
                                    ),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(collaboration.summary.clone()),
                            ),
                    )
            })
            .collect::<Vec<_>>();
        let card_bg = composer_queue_surface_background(cx.theme().is_dark());
        let header_key = expansion_key.clone();
        let expanded_rows = v_flex()
            .w_full()
            .min_w_0()
            .max_h(px(180.0))
            .overflow_y_scrollbar()
            .scroll_gutter()
            .gap_1()
            .children(rows);
        let header = h_flex()
            .id("composer-collaboration-summary")
            .w_full()
            .min_w_0()
            .min_h(px(40.0))
            .items_center()
            .gap_2()
            .px_3()
            .cursor_pointer()
            .role(Role::Group)
            .aria_label(format!("{}: {}", title, summary))
            .on_click(cx.listener(move |this, _, _, cx| {
                let expanded = this
                    .timeline_command_expansion
                    .get(&header_key)
                    .copied()
                    .unwrap_or(false);
                this.timeline_command_expansion
                    .insert(header_key.clone(), !expanded);
                cx.notify();
            }))
            .child(
                Icon::new(IconName::User)
                    .size(px(17.0))
                    .flex_none()
                    .text_color(cx.theme().primary),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .font_medium()
                    .child(title),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(summary),
            )
            .child(
                Icon::new(if expanded {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .size(px(14.0))
                .flex_none()
                .text_color(cx.theme().muted_foreground),
            );
        Some(
            v_flex()
                .id("composer-collaboration")
                .w_full()
                .min_w_0()
                .overflow_hidden()
                .rounded(px(8.0))
                .border_1()
                .border_color(cx.theme().border)
                .bg(card_bg)
                .child(header)
                // The body is already built for every frame, so the kit can own
                // the reveal (and keep it mounted) without extra render cost.
                .child(
                    Collapsible::new()
                        .w_full()
                        .open(expanded)
                        .motion_id("composer-collaboration-reveal")
                        .content(
                            div()
                                .w_full()
                                .min_w_0()
                                .border_t_1()
                                .border_color(cx.theme().border)
                                .px_3()
                                .py_2()
                                .child(expanded_rows),
                        ),
                )
                .into_any_element(),
        )
    }

    /// Fixed goal bar above the composer.
    ///
    /// Goal state is folded from the session timeline (`TimelinePayload::Goal`)
    /// and rendered outside the transcript, directly below the queued-message
    /// bar. Controls use the vocabulary the live adapter advertised with the
    /// snapshot.
    /// The active goal as the composer's extension row.
    ///
    /// Returns the row alone: the caller decides whether it rides inside the
    /// queued-message panel or wraps it in the standalone shell, so both
    /// surfaces join the composer on the same seam.
    pub(in crate::app) fn render_composer_goal_row(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.rendering_child_agent_timeline() {
            return None;
        }
        let active = current_active_goal(&self.timeline.items)?;
        let goal = active.goal.clone();
        let phase = goal.phase;
        let failed = matches!(
            phase,
            GoalPhase::Blocked | GoalPhase::UsageLimited | GoalPhase::BudgetLimited
        );
        let accent = if failed {
            cx.theme().danger
        } else if phase == GoalPhase::Complete {
            cx.theme().success
        } else {
            cx.theme().primary
        };
        let actions = active.actions.clone();
        // Re-objective is `set` on the neutral surface; `edit` is the explicit
        // verb some adapters advertise instead.
        let edit_action = if actions.contains(&GoalAction::Set) {
            Some(GoalAction::Set)
        } else if actions.contains(&GoalAction::Edit) {
            Some(GoalAction::Edit)
        } else {
            None
        };
        let show_edit = edit_action.is_some() && !phase.is_terminal();
        let show_pause = phase == GoalPhase::Active && actions.contains(&GoalAction::Pause);
        let show_resume = matches!(
            phase,
            GoalPhase::Paused | GoalPhase::Blocked | GoalPhase::UsageLimited
        ) && actions.contains(&GoalAction::Resume);
        let show_clear = !phase.is_terminal() && actions.contains(&GoalAction::Clear);

        if self.composer_plan.goal_editing {
            return Some(
                h_flex()
                    .id("composer-goal-editor")
                    .w_full()
                    .min_w_0()
                    .min_h(px(COMPOSER_GOAL_BAR_HEIGHT))
                    .items_center()
                    .gap_2()
                    .px_3()
                    .child(
                        div().min_w_0().flex_1().child(
                            Textarea::new(&self.composer_goal_edit_input)
                                .appearance(false)
                                .w_full(),
                        ),
                    )
                    .child(
                        Button::new("cancel-composer-goal-edit")
                            .xsmall()
                            .ghost()
                            .compact()
                            .size(px(26.0))
                            .icon(IconName::Close)
                            .tooltip(locale::text("Cancel edit", "取消编辑", "取消編輯"))
                            .on_click(
                                cx.listener(|this, _, _, cx| this.cancel_composer_goal_edit(cx)),
                            ),
                    )
                    .child(
                        Button::new("save-composer-goal-edit")
                            .xsmall()
                            .primary()
                            .compact()
                            .size(px(26.0))
                            .icon(IconName::Check)
                            .tooltip(locale::text("Save goal", "保存目标", "儲存目標"))
                            .on_click(
                                cx.listener(|this, _, _, cx| this.save_composer_goal_edit(cx)),
                            ),
                    )
                    .into_any_element(),
            );
        }

        let goal_label = locale::text("Goal", "目标", "目標");
        let title = if goal.objective.trim().is_empty() {
            format!("{goal_label} {}", goal_phase_label(phase))
        } else {
            format!(
                "{goal_label} {} {}",
                goal_phase_label(phase),
                goal.objective
            )
        };
        let mut meta = Vec::new();
        if let Some(seconds) = goal.time_used_seconds {
            meta.push(format_goal_duration(seconds));
        }
        if let Some(used) = goal.tokens_used {
            meta.push(match goal.token_budget {
                Some(budget) => format!("{used}/{budget}"),
                None => used.to_string(),
            });
        }
        if let (Some(started), Some(max)) = (goal.rounds_started, goal.max_rounds) {
            meta.push(format!("{started}/{max}"));
        }

        Some(
            h_flex()
                .id("composer-goal-bar")
                .w_full()
                .min_w_0()
                .min_h(px(COMPOSER_GOAL_BAR_HEIGHT))
                .items_center()
                .gap_2()
                .px_3()
                .child(
                    Icon::new(IconName::Map)
                        .size(px(16.0))
                        .flex_none()
                        .text_color(accent),
                )
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .text_sm()
                        .font_medium()
                        .child(title),
                )
                .when(!meta.is_empty(), |this| {
                    this.child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(meta.join(" · ")),
                    )
                })
                .when(show_edit, |this| {
                    this.child(
                        Button::new("composer-goal-edit")
                            .xsmall()
                            .ghost()
                            .compact()
                            .size(px(28.0))
                            .icon(Icon::default().path("icons/vibex/pencil.svg"))
                            .tooltip(locale::text("Edit goal", "编辑目标", "編輯目標"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.begin_composer_goal_edit(window, cx)
                            })),
                    )
                })
                .when(show_pause, |this| {
                    this.child(
                        Button::new("composer-goal-pause")
                            .xsmall()
                            .ghost()
                            .compact()
                            .size(px(28.0))
                            .icon(IconName::Pause)
                            .tooltip(locale::text("Pause goal", "暂停目标", "暫停目標"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.control_session_goal(GoalAction::Pause, None, cx);
                            })),
                    )
                })
                .when(show_resume, |this| {
                    this.child(
                        Button::new("composer-goal-resume")
                            .xsmall()
                            .ghost()
                            .compact()
                            .size(px(28.0))
                            .icon(IconName::Play)
                            .tooltip(locale::text("Resume goal", "继续目标", "繼續目標"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.control_session_goal(GoalAction::Resume, None, cx);
                            })),
                    )
                })
                .when(show_clear, |this| {
                    this.child(
                        Button::new("composer-goal-clear")
                            .xsmall()
                            .ghost()
                            .compact()
                            .size(px(28.0))
                            .icon(IconName::Close)
                            .tooltip(locale::text("Clear goal", "清除目标", "清除目標"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.control_session_goal(GoalAction::Clear, None, cx);
                            })),
                    )
                })
                .into_any_element(),
        )
    }

    /// The goal bar when no queued-message panel sits above it.
    ///
    /// It wears the queue panel's shell — top corners rounded, bottom edge
    /// open — so the two extension surfaces meet the composer on one seam
    /// instead of a straight edge butting into a rounded corner.
    pub(in crate::app) fn render_composer_goal(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let failed = current_active_goal(&self.timeline.items).is_some_and(|active| {
            matches!(
                active.goal.phase,
                GoalPhase::Blocked | GoalPhase::UsageLimited | GoalPhase::BudgetLimited
            )
        });
        let row = self.render_composer_goal_row(cx)?;
        Some(
            v_flex()
                .id("composer-goal")
                .w_full()
                .min_w_0()
                .overflow_hidden()
                .rounded_tl(px(COMPOSER_SURFACE_RADIUS))
                .rounded_tr(px(COMPOSER_SURFACE_RADIUS))
                .border_1()
                .border_b_0()
                .border_color(if failed {
                    cx.theme().danger.opacity(0.38)
                } else {
                    cx.theme().border
                })
                .bg(composer_queue_surface_background(cx.theme().is_dark()))
                .child(row)
                .into_any_element(),
        )
    }

    pub(in crate::app) fn render_composer_plan(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let session_id = self.view_session_id.as_ref()?;
        let plan = current_agent_plan(&self.timeline.items)?;
        let identity = composer_plan_identity(session_id, &plan, &self.timeline.items);
        if self.composer_plan.dismissed.contains(&identity) {
            return None;
        }

        let locale = self.resolved_locale();
        let complete = plan.is_complete();
        let current_step_number = plan.current_step_number();
        let total_steps = plan.steps.len();
        let completed_steps = plan.completed_step_count();
        let progress = completed_steps as f32 / total_steps as f32 * 100.0;
        let current_step = plan.steps.get(current_step_number.saturating_sub(1));
        let failed = current_step.is_some_and(|step| step.status == PlanStepStatus::Failed);
        let accent = if complete {
            cx.theme().success
        } else if failed {
            cx.theme().danger
        } else {
            cx.theme().primary
        };
        let plan_title = if plan.title.trim().is_empty() {
            locale::text("Current plan", "当前计划", "目前計劃").to_string()
        } else {
            plan.title.clone()
        };
        let current_step_title = current_step
            .map(|step| step.title.trim())
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| locale::text("Plan in progress", "计划进行中", "計劃進行中"));
        let progress_label = composer_plan_progress_label(locale, current_step_number, total_steps);
        let completed_label =
            composer_plan_completed_steps_label(locale, completed_steps, total_steps);
        let aria_label = format!("{plan_title}: {current_step_title}; {progress_label}");
        let tooltip_plan = plan.clone();
        let tooltip_title = SharedString::from(plan_title.clone());
        let tooltip_completed_label = SharedString::from(completed_label.clone());
        let expanded = self.composer_plan.expanded.as_ref() == Some(&identity);
        let toggle_identity = identity.clone();
        let button_identity = identity.clone();
        let dismiss_identity = identity.clone();
        let plan_expand_key = format!("composer-plan-icon:expand:{}", session_id.as_str());
        let plan_dismiss_key = format!("composer-plan-icon:dismiss:{}", session_id.as_str());
        let summary = h_flex()
            .id("composer-plan-summary")
            .w_full()
            .min_w_0()
            .h(px(40.0))
            .items_center()
            .gap_2()
            .px_3()
            .cursor_pointer()
            .role(Role::Group)
            .aria_label(aria_label)
            .when(!expanded, |this| {
                this.rounded(px(8.0))
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(composer_queue_surface_background(cx.theme().is_dark()))
                    .hover(|style| {
                        style
                            .bg(cx.theme().accent)
                            .border_color(accent.opacity(0.38))
                    })
            })
            .when(expanded, |this| {
                this.border_t_1()
                    .border_color(cx.theme().border.opacity(0.72))
            })
            .on_click(cx.listener({
                let plan_session_id = Some(session_id.clone());
                move |this, _, _, cx| {
                    this.with_session_view_for_render(plan_session_id.as_ref(), |this| {
                        if this.composer_plan.expanded.as_ref() == Some(&toggle_identity) {
                            this.composer_plan.expanded = None;
                        } else {
                            this.composer_plan.expanded = Some(toggle_identity.clone());
                        }
                    });
                    cx.notify();
                }
            }))
            .child(if complete {
                Icon::new(IconName::CircleCheck)
                    .size(px(24.0))
                    .text_color(cx.theme().success)
                    .into_any_element()
            } else {
                ProgressCircle::new(format!(
                    "composer-plan-progress-{}",
                    plan.turn_anchor_sequence
                ))
                .value(progress)
                .color(accent)
                .size(px(24.0))
                .into_any_element()
            })
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_sm()
                    .font_medium()
                    .child(format!("{plan_title} · {current_step_title}")),
            )
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(if failed {
                        cx.theme().danger
                    } else {
                        cx.theme().muted_foreground
                    })
                    .child(progress_label),
            )
            .child(crate::animated_icon::hover_icon_wrapper(
                plan_expand_key.clone(),
                cx.entity_id(),
                Button::new("toggle-composer-plan-expanded")
                    .xsmall()
                    .ghost()
                    .compact()
                    .size(px(28.0))
                    .p(px(0.0))
                    .child(
                        crate::animated_icon::AnimatedIcon::for_hover_key(
                            if expanded {
                                crate::animated_icon::AnimatedIconKind::Minimize
                            } else {
                                crate::animated_icon::AnimatedIconKind::Maximize
                            },
                            &plan_expand_key,
                        )
                        .size(px(12.0)),
                    )
                    .tooltip(if expanded {
                        locale::text("Collapse plan", "折叠计划", "摺疊計劃")
                    } else {
                        locale::text("Expand plan", "展开计划", "展開計劃")
                    })
                    .on_click(cx.listener({
                        let plan_session_id = Some(session_id.clone());
                        move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.with_session_view_for_render(plan_session_id.as_ref(), |this| {
                                if this.composer_plan.expanded.as_ref() == Some(&button_identity) {
                                    this.composer_plan.expanded = None;
                                } else {
                                    this.composer_plan.expanded = Some(button_identity.clone());
                                }
                            });
                            cx.notify();
                        }
                    })),
            ))
            .child(crate::animated_icon::hover_icon_wrapper(
                plan_dismiss_key.clone(),
                cx.entity_id(),
                Button::new("dismiss-composer-plan")
                    .xsmall()
                    .ghost()
                    .compact()
                    .size(px(28.0))
                    .p(px(0.0))
                    .child(
                        crate::animated_icon::AnimatedIcon::for_hover_key(
                            crate::animated_icon::AnimatedIconKind::Close,
                            &plan_dismiss_key,
                        )
                        .size(px(12.0)),
                    )
                    .tooltip(locale::text("Close plan", "关闭计划", "關閉計劃"))
                    .on_click(cx.listener({
                        let plan_session_id = Some(session_id.clone());
                        move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.with_session_view_for_render(plan_session_id.as_ref(), |this| {
                                this.composer_plan
                                    .dismissed
                                    .insert(dismiss_identity.clone());
                                if this.composer_plan.expanded.as_ref() == Some(&dismiss_identity) {
                                    this.composer_plan.expanded = None;
                                }
                            });
                            cx.notify();
                        }
                    })),
            ))
            .when(!expanded, |this| {
                this.tooltip(move |window, cx| {
                    Tooltip::element({
                        let plan = tooltip_plan.clone();
                        let title = tooltip_title.clone();
                        let completed_label = tooltip_completed_label.clone();
                        move |_, cx| {
                            render_composer_plan_details(
                                &plan,
                                title.clone(),
                                completed_label.clone(),
                                "tooltip",
                                Some(COMPOSER_PLAN_TOOLTIP_WIDTH),
                                COMPOSER_PLAN_TOOLTIP_MAX_HEIGHT,
                                cx,
                            )
                        }
                    })
                    .m_0()
                    .p_0()
                    .build(window, cx)
                })
                .tooltip_show_delay(COMPOSER_PLAN_TOOLTIP_DELAY)
            });

        if !expanded {
            return Some(summary.into_any_element());
        }

        Some(
            v_flex()
                .id("composer-plan-status")
                .w_full()
                .min_w_0()
                .overflow_hidden()
                .rounded(px(8.0))
                .border_1()
                .border_color(cx.theme().border)
                .bg(composer_queue_surface_background(cx.theme().is_dark()))
                .child(render_composer_plan_details(
                    &plan,
                    SharedString::from(plan_title),
                    SharedString::from(completed_label),
                    "expanded",
                    None,
                    COMPOSER_PLAN_EXPANDED_MAX_HEIGHT,
                    cx,
                ))
                .child(summary)
                .into_any_element(),
        )
    }

    pub(in crate::app) fn render_composer_queue(
        &mut self,
        goal_row: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let session_id = self.view_session_id.clone()?;
        let messages = self
            .composer_queue
            .iter()
            .filter(|message| message.session_id == session_id)
            .cloned()
            .collect::<Vec<_>>();
        if messages.is_empty() {
            return None;
        }
        let paused = self
            .composer_queue_paused_session_ids
            .contains(session_id.as_str())
            && !self
                .composer_queue_edit_paused_session_ids
                .contains(session_id.as_str());
        let auto_send =
            composer_queue_auto_send_enabled(&self.composer_queue_manual_session_ids, &session_id);
        let editing_id = self.composer_queue_editing_id;
        // Native steering is offered only when the live Agent runtime proved
        // the capability and a turn is actually running to steer into.
        let native_steering_available = self
            .native_steering_supported_session_ids
            .contains(session_id.as_str())
            && self.agent_session_is_active(&session_id);
        let resume_session_id = paused.then(|| session_id.clone());
        let mode_session_id = session_id.clone();
        let clear_session_id = session_id.clone();
        let mode_label = if auto_send {
            locale::text("Auto send", "自动发送", "自動傳送")
        } else {
            locale::text("Manual send", "手动发送", "手動傳送")
        };
        let queue_owner = cx.entity_id();
        let queue_hover_track =
            SharedString::from(format!("composer-queue-hover:{}", session_id.as_str()));
        let queue_glide_color = crate::glide_fill::glide_popover_color(cx);
        let mut queue = v_flex()
            .id("composer-message-queue")
            .relative()
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .rounded_tl(px(COMPOSER_SURFACE_RADIUS))
            .rounded_tr(px(COMPOSER_SURFACE_RADIUS))
            .border_1()
            .border_b_0()
            .border_color(cx.theme().border)
            .bg(composer_queue_surface_background(cx.theme().is_dark()))
            .on_hover(crate::glide_fill::glide_container_listener(
                queue_owner,
                queue_hover_track.clone(),
            ))
            .child(crate::glide_fill::glide_backdrop(
                queue_hover_track.clone(),
                queue_glide_color,
                editing_id.is_some(),
            ))
            .child(
                h_flex()
                    .id("composer-queue-header")
                    .w_full()
                    .min_h(px(COMPOSER_QUEUE_HEADER_HEIGHT))
                    .items_center()
                    .gap_2()
                    .border_b_1()
                    .border_color(cx.theme().border.opacity(0.72))
                    .px_3()
                    .child(
                        h_flex()
                            .min_w_0()
                            .flex_1()
                            .items_center()
                            .gap_2()
                            .child(
                                Icon::new(IconName::Inbox)
                                    .xsmall()
                                    .text_color(cx.theme().muted_foreground),
                            )
                            .when(paused, |this| {
                                this.child(
                                    div()
                                        .min_w_0()
                                        .flex_1()
                                        .truncate()
                                        .text_xs()
                                        .font_medium()
                                        .child(locale::text(
                                            "Queue paused because you interrupted",
                                            "队列因你中断运行而暂停",
                                            "佇列因你中斷執行而暫停",
                                        )),
                                )
                            }),
                    )
                    .when_some(resume_session_id, |this, resume_session_id| {
                        this.child(button_with_aria_label(
                            Button::new("resume-composer-queue")
                                .xsmall()
                                .ghost()
                                .compact()
                                .size(px(28.0))
                                .icon(IconName::Play)
                                .tooltip(locale::text(
                                    "Resume queued messages",
                                    "恢复队列发送",
                                    "恢復佇列傳送",
                                ))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.resume_composer_queue(
                                        resume_session_id.clone(),
                                        window,
                                        cx,
                                    )
                                })),
                            locale::text("Resume queued messages", "恢复队列发送", "恢復佇列傳送"),
                        ))
                    })
                    .child(
                        Button::new("toggle-composer-queue-send-mode")
                            .xsmall()
                            .secondary()
                            .compact()
                            .h(px(28.0))
                            .px_2()
                            .rounded(px(7.0))
                            .label(mode_label)
                            .child(
                                Icon::new(IconName::ChevronsUpDown)
                                    .xsmall()
                                    .text_color(cx.theme().muted_foreground),
                            )
                            .tooltip(if auto_send {
                                locale::text(
                                    "Switch to manual queue sending",
                                    "切换为手动发送队列消息",
                                    "切換為手動傳送佇列訊息",
                                )
                            } else {
                                locale::text(
                                    "Switch to automatic queue sending",
                                    "切换为自动发送队列消息",
                                    "切換為自動傳送佇列訊息",
                                )
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.toggle_composer_queue_send_mode(
                                    mode_session_id.clone(),
                                    window,
                                    cx,
                                )
                            })),
                    )
                    .child(button_with_aria_label(
                        Button::new("clear-composer-queue")
                            .xsmall()
                            .ghost()
                            .compact()
                            .size(px(28.0))
                            .icon(sidebar_icon("icons/vibex/trash-2.svg"))
                            .tooltip(locale::text(
                                "Clear queued messages",
                                "清空排队消息",
                                "清空佇列訊息",
                            ))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.clear_composer_queue_with_undo(
                                    clear_session_id.clone(),
                                    window,
                                    cx,
                                )
                            })),
                        locale::text("Clear queued messages", "清空排队消息", "清空佇列訊息"),
                    )),
            );
        for message in messages {
            let message_id = message.id;
            let display_text = message.display_text();
            let attachment_count = message.attachments.len();
            let hover_group = SharedString::from(format!("composer-queue-row-{message_id}"));
            let active_drop_after = self.composer_queue_drop_target.as_ref().and_then(|target| {
                (cx.has_active_drag() && target.message_id == message_id).then_some(target.after)
            });
            let drag_payload = ComposerQueueDrag {
                message_id,
                session_id: session_id.clone(),
                label: display_text.clone().into(),
            };
            let drag_entity = cx.weak_entity();
            let drag_target_session_id = session_id.clone();
            let drop_target_session_id = session_id.clone();
            let queue_edit_geometry_entity = cx.weak_entity();
            let editing = editing_id == Some(message_id);
            // The save gate reads the edited buffer, not the stored message: a
            // pasted image alone is a saveable edit even when the queued message
            // had no attachments, and a message whose only attachment was just
            // removed must stop offering a save that would silently no-op.
            let can_save_edit = editing && {
                let raw_text = self.composer_queue_edit_input.read(cx).value().to_string();
                let (text, attachments) =
                    composer_submission_payload(&raw_text, &self.composer_queue_edit_attachments);
                !text.trim().is_empty() || !attachments.is_empty()
            };
            let content = if editing {
                h_flex()
                    .min_w_0()
                    .flex_1()
                    .items_center()
                    .gap_1()
                    .child(
                        v_flex().min_w_0().flex_1().gap_1().child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .on_prepaint(move |bounds, _, cx| {
                                    let _ = queue_edit_geometry_entity.update(cx, |this, cx| {
                                        if this.composer_queue_edit_geometry.input_bounds
                                            != Some(bounds)
                                        {
                                            this.composer_queue_edit_geometry.input_bounds =
                                                Some(bounds);
                                            cx.notify();
                                        }
                                    });
                                })
                                .capture_action(cx.listener(
                                    |this, _: &InputBackspace, window, cx| {
                                        this.capture_queue_inline_attachment_edit(
                                            InlineAttachmentEdit::Backspace,
                                            window,
                                            cx,
                                        )
                                    },
                                ))
                                .capture_action(cx.listener(|this, _: &InputDelete, window, cx| {
                                    this.capture_queue_inline_attachment_edit(
                                        InlineAttachmentEdit::Delete,
                                        window,
                                        cx,
                                    )
                                }))
                                .capture_action(cx.listener(
                                    |this, _: &InputMoveLeft, window, cx| {
                                        this.capture_queue_inline_attachment_edit(
                                            InlineAttachmentEdit::Left,
                                            window,
                                            cx,
                                        )
                                    },
                                ))
                                .capture_action(cx.listener(
                                    |this, _: &InputMoveRight, window, cx| {
                                        this.capture_queue_inline_attachment_edit(
                                            InlineAttachmentEdit::Right,
                                            window,
                                            cx,
                                        )
                                    },
                                ))
                                .capture_action(cx.listener(|this, _: &InputPaste, window, cx| {
                                    this.capture_composer_queue_edit_paste(window, cx)
                                }))
                                .child(
                                    Textarea::new(&self.composer_queue_edit_input)
                                        .appearance(false)
                                        .w_full(),
                                ),
                        ),
                    )
                    .child(
                        Button::new(format!("cancel-composer-queue-edit-{message_id}"))
                            .xsmall()
                            .ghost()
                            .compact()
                            .size(px(26.0))
                            .icon(IconName::Close)
                            .tooltip(locale::text("Cancel edit", "取消编辑", "取消編輯"))
                            .on_click(
                                cx.listener(|this, _, _, cx| this.cancel_composer_queue_edit(cx)),
                            ),
                    )
                    .child(
                        Button::new(format!("save-composer-queue-edit-{message_id}"))
                            .xsmall()
                            .primary()
                            .compact()
                            .size(px(26.0))
                            .icon(IconName::Check)
                            .tooltip(locale::text("Save edit", "保存编辑", "儲存編輯"))
                            .disabled(!can_save_edit)
                            .on_click(
                                cx.listener(|this, _, _, cx| this.save_composer_queue_edit(cx)),
                            ),
                    )
                    .into_any_element()
            } else {
                h_flex()
                    .min_w_0()
                    .flex_1()
                    .items_center()
                    .gap_2()
                    .child(
                        v_flex()
                            .min_w_0()
                            .flex_1()
                            .gap_1()
                            .py(px(6.0))
                            .child(self.render_composer_queue_inline_content(
                                message_id,
                                &message.text,
                                &message.attachments,
                                &message.mentions,
                                cx,
                            ))
                            .when_some(message.scheduled_at_ms, |this, at_ms| {
                                this.child(self.render_scheduled_queue_status(
                                    at_ms,
                                    &session_id,
                                    cx,
                                ))
                            }),
                    )
                    .when(attachment_count > 0, |this| {
                        this.child(
                            div()
                                .flex_none()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(match self.resolved_locale() {
                                    locale::ResolvedLocale::En => {
                                        format!("{attachment_count} attachment(s)")
                                    }
                                    locale::ResolvedLocale::ZhCn => {
                                        format!("{attachment_count} 个附件")
                                    }
                                    locale::ResolvedLocale::ZhTw => {
                                        format!("{attachment_count} 個附件")
                                    }
                                    _ => {
                                        format!("{attachment_count} attachment(s)")
                                    }
                                }),
                        )
                    })
                    .when(native_steering_available, |this| {
                        this.child(button_with_aria_label(
                            Button::new(format!("native-steer-composer-queue-{message_id}"))
                                .xsmall()
                                .ghost()
                                .compact()
                                .h(px(26.0))
                                .px_2()
                                .rounded(px(7.0))
                                .icon(sidebar_icon("icons/vibex/corner-down-right.svg"))
                                .label(locale::text("Steer", "引导", "引導"))
                                .tooltip(locale::text(
                                    "Steer the running turn",
                                    "引导当前运行",
                                    "引導目前執行",
                                ))
                                .disabled(
                                    self.agent_action_pending
                                        || self.in_flight_native_steer_for_session(&session_id)
                                        || self
                                            .in_flight_interrupt_sessions
                                            .contains(session_id.as_str()),
                                )
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.native_steer_composer_queue_message(message_id, window, cx)
                                })),
                            locale::text("Steer the running turn", "引导当前运行", "引導目前執行"),
                        ))
                    })
                    .child(self.render_message_schedule_button(
                        MessageScheduleTarget::Queued(message_id),
                        !self.agent_action_pending,
                        cx,
                    ))
                    .child(button_with_aria_label(
                        Button::new(format!("send-composer-queue-{message_id}"))
                            .xsmall()
                            .ghost()
                            .compact()
                            .size(px(26.0))
                            .icon(sidebar_icon("icons/vibex/send.svg"))
                            .tooltip(locale::text(
                                "Send queued message",
                                "发送排队消息",
                                "傳送排隊訊息",
                            ))
                            .disabled(
                                self.agent_action_pending
                                    || self.in_flight_native_steer_for_session(&session_id)
                                    || self
                                        .in_flight_interrupt_sessions
                                        .contains(session_id.as_str()),
                            )
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.steer_composer_queue_message(message_id, window, cx)
                            })),
                        locale::text("Send queued message", "发送排队消息", "傳送排隊訊息"),
                    ))
                    .child(button_with_aria_label(
                        Button::new(format!("edit-composer-queue-{message_id}"))
                            .xsmall()
                            .ghost()
                            .compact()
                            .size(px(26.0))
                            .icon(sidebar_icon("icons/vibex/pencil.svg"))
                            .tooltip(locale::text(
                                "Edit queued message",
                                "编辑排队消息",
                                "編輯排隊訊息",
                            ))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.begin_composer_queue_edit(message_id, window, cx)
                            })),
                        locale::text("Edit queued message", "编辑排队消息", "編輯排隊訊息"),
                    ))
                    .child(button_with_aria_label(
                        Button::new(format!("delete-composer-queue-{message_id}"))
                            .xsmall()
                            .ghost()
                            .compact()
                            .size(px(26.0))
                            .icon(sidebar_icon("icons/vibex/trash-2.svg"))
                            .tooltip(locale::text(
                                "Delete queued message",
                                "删除排队消息",
                                "刪除排隊訊息",
                            ))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.delete_composer_queue_message(message_id, window, cx)
                            })),
                        locale::text("Delete queued message", "删除排队消息", "刪除排隊訊息"),
                    ))
                    .into_any_element()
            };
            let queue_row_key = SharedString::from(format!("queue-row-{message_id}"));
            queue = queue.child(
                h_flex()
                    .id(format!("composer-queue-row-{message_id}"))
                    .group(hover_group.clone())
                    .relative()
                    .w_full()
                    .min_w_0()
                    .min_h(px(COMPOSER_QUEUE_ROW_HEIGHT))
                    .on_hover(crate::glide_fill::glide_row_listener(
                        queue_owner,
                        queue_hover_track.clone(),
                        queue_row_key.clone(),
                        editing,
                    ))
                    .on_prepaint(crate::glide_fill::glide_row_prepaint(
                        queue_hover_track.clone(),
                        queue_row_key,
                        crate::glide_fill::GLIDE_ROW_RADIUS_SM,
                        editing,
                    ))
                    .when(editing, |this| {
                        this.min_h(px(COMPOSER_QUEUE_EDIT_ROW_HEIGHT))
                    })
                    // The queue panel lives inside the composer's own drop
                    // region, so while a row is being edited the row claims
                    // files for the queue edit before they reach the composer.
                    .when(editing, |this| {
                        this.on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                            this.add_composer_queue_edit_paths(paths, window, cx)
                        }))
                    })
                    .items_center()
                    .gap_1()
                    .px_3()
                    .when(active_drop_after.is_some(), |this| {
                        this.bg(cx.theme().tokens.drop_target)
                    })
                    .when_some(active_drop_after, |this, after| {
                        this.child(
                            div()
                                .absolute()
                                .left_0()
                                .right_0()
                                .h(px(2.0))
                                .bg(cx.theme().drag_border)
                                .map(|line| if after { line.bottom_0() } else { line.top_0() }),
                        )
                    })
                    .on_drag_move(cx.listener(
                        move |this, event: &DragMoveEvent<ComposerQueueDrag>, _, cx| {
                            let drag = event.drag(cx);
                            let next = (event.bounds.contains(&event.event.position)
                                && drag.message_id != message_id
                                && drag.session_id == drag_target_session_id)
                                .then_some(ComposerQueueDropTarget {
                                    message_id,
                                    after: event.event.position.y >= event.bounds.center().y,
                                });
                            if this.composer_queue_drop_target != next {
                                this.composer_queue_drop_target = next;
                                cx.notify();
                            }
                        },
                    ))
                    .on_drop(
                        cx.listener(move |this, drag: &ComposerQueueDrag, window, cx| {
                            let target = this.composer_queue_drop_target.take();
                            if drag.session_id == drop_target_session_id
                                && let Some(target) =
                                    target.filter(|target| target.message_id == message_id)
                            {
                                this.move_composer_queue_message_relative(
                                    drag.message_id,
                                    target.message_id,
                                    target.after,
                                    window,
                                    cx,
                                );
                            } else {
                                cx.notify();
                            }
                        }),
                    )
                    .child(
                        div()
                            .id(format!("composer-queue-drag-{message_id}"))
                            .size(px(20.0))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_grab()
                            .opacity(0.52)
                            .group_hover(&hover_group, |style| style.opacity(1.0))
                            .on_drag(drag_payload, move |drag, _, _, cx| {
                                cx.stop_propagation();
                                let _ = drag_entity.update(cx, |this, cx| {
                                    this.composer_queue_drop_target = None;
                                    cx.notify();
                                });
                                cx.new(|_| drag.clone())
                            })
                            .child(
                                sidebar_icon("icons/vibex/corner-down-right.svg").size(px(13.0)),
                            ),
                    )
                    .child(content),
            );
        }
        // The goal row is the last row of the same surface, so the queued
        // messages and the goal read as one card instead of two stacked
        // rounded boxes with a seam between them.
        if let Some(goal_row) = goal_row {
            queue = queue.child(
                div()
                    .w_full()
                    .min_w_0()
                    .border_t_1()
                    .border_color(cx.theme().border.opacity(0.72))
                    .child(goal_row),
            );
        }
        Some(queue.into_any_element())
    }

    /// The line under the Composer's surface.
    ///
    /// The surface is for composing; the line under it answers for the session
    /// as a whole. On the left sit the Agent and the project the reader is
    /// talking to; on the right sit the instruments that act on the whole
    /// session — the message schedule, the terminal, and the context-usage
    /// ring, in that order. The clock and the terminal used to be surface
    /// controls; they moved here because neither of them edits the draft, so
    /// neither belongs inside the box the reader types into.
    pub(in crate::app) fn render_composer_footer(
        &mut self,
        enabled: bool,
        inset: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let locale = self.resolved_locale();
        // Both halves read the borrowed view — a group pane composes for its
        // own session, so the line names that session's Agent and project even
        // while the sidebar highlights another pane.
        let (agent_identity, project_name) = match self.view_session() {
            Some(session) => {
                let agent = self
                    .session_desired_agent_id(session.id.as_str())
                    .unwrap_or(&session.agent_id)
                    .to_string();
                let project = self
                    .workspaces
                    .iter()
                    .find(|(project, _)| project.id == session.project_id)
                    .map_or_else(
                        || project_name_from_root(locale, &session.workspace_root),
                        |(project, _)| project_display_name(locale, project),
                    );
                (Some(agent), Some(project))
            }
            None => (None, None),
        };
        let session_id = self.view_session_id.clone();
        let controls_enabled = enabled && !self.agent_action_pending;
        // The left half is a caption, not a control: the mark is a hair under
        // the instrument glyphs beside it and both parts take the muted ink,
        // so the line names the session without competing with the surface
        // above it or the instruments on its own right.
        let caption_ink = cx.theme().muted_foreground.opacity(0.92);
        let mut leading = h_flex().min_w_0().items_center().gap(px(6.0));
        let hover_agent_id = agent_identity.clone();
        let hover_agent_label = hover_agent_id
            .as_deref()
            .map(|id| {
                vibex_core::builtin_agent_definitions()
                    .into_iter()
                    .find(|def| def.id.as_str() == id)
                    .map(|def| def.label)
                    .unwrap_or_else(|| id.to_string())
            })
            .unwrap_or_else(|| "Agent".to_string());
        let hover_model_label = self.runtime_selection.as_ref().and_then(|sel| {
            sel.effective
                .model
                .model_id()
                .or_else(|| sel.desired.model.model_id())
                .map(ToString::to_string)
        });
        let hover_token_usage = self.token_usage.clone();

        if let Some(identity) = agent_identity {
            leading = leading.child(agent_brand_icon(
                &identity,
                px(COMPOSER_FOOTER_MARK_SIZE),
                Some(caption_ink),
            ));
        }
        if let Some(name) = project_name {
            leading = leading.child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .font_medium()
                    .text_color(caption_ink)
                    .child(name),
            );
        }
        let plugin_status_widgets = self.plugin_slots.render_status_bar_plugin_widgets(cx);
        if !plugin_status_widgets.is_empty() {
            leading = leading.children(plugin_status_widgets);
        }
        let mut trailing = h_flex()
            .flex_none()
            .items_center()
            .gap(px(COMPOSER_FOOTER_GAP));
        if let Some(session_id) = session_id {
            let usage_session_id = session_id.clone();
            let hover_context_session_id = session_id.clone();
            let open_stats_session_id = session_id.clone();
            let hover_card_id = format!("composer-usage-hover-card:{}", session_id.as_str());
            trailing = trailing
                .child(self.render_prompt_drafts_button_sized(
                    PromptDraftTarget::Session(session_id.clone()),
                    controls_enabled,
                    COMPOSER_FOOTER_CONTROL_SIZE,
                    COMPOSER_FOOTER_GLYPH_SIZE,
                    cx,
                ))
                .child(self.render_message_schedule_button_sized(
                    MessageScheduleTarget::Session(session_id),
                    controls_enabled,
                    COMPOSER_FOOTER_CONTROL_SIZE,
                    COMPOSER_FOOTER_GLYPH_SIZE,
                    cx,
                ))
                .child(self.render_composer_terminal_menu(
                    COMPOSER_FOOTER_CONTROL_SIZE,
                    COMPOSER_FOOTER_GLYPH_SIZE,
                    cx,
                ));
            let app_weak = cx.entity().downgrade();
            let app_weak_open = app_weak.clone();
            let open_agent_id = hover_agent_id.clone();
            let usage_button = button_with_aria_label(
                Button::new("open-session-usage")
                    .ghost()
                    .compact()
                    .size(px(COMPOSER_FOOTER_CONTROL_SIZE))
                    // The ring is the button's whole content, so the seat
                    // gives it every point it has: the kit's inset padding
                    // would clip the readout on all four sides of a 22px
                    // square. Same rule as the terminal control above.
                    .p(px(0.0))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_usage(Some(usage_session_id.clone()), cx);
                    }))
                    .child(render_cache_token_ring(
                        self.token_usage.as_ref(),
                        COMPOSER_FOOTER_CONTROL_SIZE,
                        cx,
                    )),
                locale::text("Open usage statistics", "打开用量统计", "開啟用量統計"),
            );
            let usage_hover_card = HoverCard::new(hover_card_id)
                .anchor(Anchor::BottomRight)
                .open_delay(Duration::from_millis(160))
                .close_delay(Duration::from_millis(260))
                .p_0()
                .trigger(usage_button)
                .on_open_change(move |open, _, cx| {
                    if *open && let Some(ref aid) = open_agent_id {
                        let aid = aid.clone();
                        let _ = app_weak_open.update(cx, |this, cx| {
                            this.request_agent_subscription_quota(&aid, false, cx);
                        });
                    }
                })
                .content(move |_, window, cx| {
                    let hover_entity = cx.entity().downgrade();
                    let (active_tab, quota, quota_loading, context_map) = app_weak
                        .upgrade()
                        .map(|app| {
                            let state = app.read(cx);
                            let quota = hover_agent_id
                                .as_deref()
                                .and_then(|id| state.agent_subscription_quotas.get(id).cloned());
                            let loading = hover_agent_id
                                .as_deref()
                                .is_some_and(|id| state.agent_quota_loading.contains(id));
                            let timeline_items = if state.view_session_id.as_ref()
                                == Some(&hover_context_session_id)
                            {
                                &state.timeline.items
                            } else if let Some(view) =
                                state.session_views.get(hover_context_session_id.as_str())
                            {
                                &view.timeline.items
                            } else {
                                &state.timeline.items
                            };
                            let context_map = Some(crate::context_map::build_session_context_map(
                                timeline_items,
                                hover_token_usage.as_ref(),
                            ));
                            (state.composer_usage_hover_tab, quota, loading, context_map)
                        })
                        .unwrap_or((ComposerUsageHoverTab::Session, None, false, None));

                    let tab_app = app_weak.clone();
                    let tab_hover = hover_entity.clone();
                    let refresh_app = app_weak.clone();
                    let refresh_hover = hover_entity.clone();
                    let refresh_agent = hover_agent_id.clone();
                    let open_stats_app = app_weak.clone();
                    let open_stats_sid = open_stats_session_id.clone();
                    let redraw_hover = hover_entity.clone();

                    render_composer_usage_hover_card(
                        ComposerUsageHoverModel {
                            locale,
                            active_tab,
                            agent_label: hover_agent_label.clone(),
                            model_label: hover_model_label.clone(),
                            token_usage: hover_token_usage.clone(),
                            context_map,
                            quota,
                            quota_loading,
                        },
                        ComposerUsageHoverCallbacks {
                            on_select_tab: Box::new(move |tab, _, cx| {
                                let _ = tab_app.update(cx, |this, cx| {
                                    this.composer_usage_hover_tab = tab;
                                    cx.notify();
                                });
                                let _ = tab_hover.update(cx, |_, cx| cx.notify());
                            }),
                            on_refresh_quota: Box::new(move |_, cx| {
                                if let Some(ref aid) = refresh_agent {
                                    let aid = aid.clone();
                                    let _ = refresh_app.update(cx, |this, cx| {
                                        this.request_agent_subscription_quota(&aid, true, cx);
                                    });
                                    let _ = refresh_hover.update(cx, |_, cx| cx.notify());
                                }
                            }),
                            on_open_usage: Box::new(move |_, cx| {
                                let sid = open_stats_sid.clone();
                                let _ = open_stats_app.update(cx, |this, cx| {
                                    this.open_usage(Some(sid), cx);
                                });
                            }),
                            on_redraw: Box::new(move |_, cx| {
                                let _ = redraw_hover.update(cx, |_, cx| cx.notify());
                            }),
                        },
                        window,
                        cx,
                    )
                });
            trailing = trailing.child(usage_hover_card);
        }
        h_flex()
            .id("composer-footer")
            .debug_selector(|| "composer-footer".to_string())
            .w_full()
            .min_w_0()
            // Both halves share one baseline: the row is as tall as its
            // instruments, and the caption centres on them instead of
            // floating below the surface's radius.
            .min_h(px(COMPOSER_FOOTER_CONTROL_SIZE))
            .items_center()
            .justify_between()
            .gap_2()
            .px(px(inset))
            .pt(px(COMPOSER_FOOTER_TOP_PADDING))
            .child(leading)
            .child(trailing)
            .into_any_element()
    }

    /// Renders the composer of the borrowed view.
    ///
    /// `enabled` is false for a group pane that does not hold the keyboard: the
    /// pane still shows its session's composer, but the surface is dimmed and
    /// rejects edits until the pane is clicked. Its textarea stays focusable
    /// while it is inert — see the `readonly` note on the textarea — so the
    /// click that focuses the pane also places the caret.
    pub(in crate::app) fn render_composer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        enabled: bool,
        pane_focused: bool,
    ) -> AnyElement {
        let composer_input = self.ensure_composer_input(window, cx);
        // A pane selection hands the keyboard to the pane's content, and the
        // caret is how a conversation pane shows it. The composer only exists
        // once this pane's session view is borrowed, so the click leaves a
        // request and this frame is where it lands. The request is one shot:
        // the pane stays selected for many frames, and re-focusing on each of
        // them would take the caret away from whatever else the reader picked
        // inside the pane.
        let composer_focus_requested = pane_focused
            && enabled
            && self.view_session_id.as_ref().is_some_and(|session_id| {
                self.session_group_composer_focus_request.as_deref() == Some(session_id.as_str())
            });
        if composer_focus_requested {
            self.session_group_composer_focus_request = None;
            if !self.composer_terminal_mode {
                let input = composer_input.clone();
                cx.defer_in(window, move |_, window, cx| {
                    input.update(cx, |input, cx| input.focus(window, cx));
                });
            }
        }
        if self.composer_terminal_mode {
            return self.render_composer_terminal(window, cx);
        }
        // The pane's own bounds, measured by its last prepaint. A split paints
        // one composer per pane and every prepaint hook runs after the tree is
        // built, so the measurement is parked by session instead of written
        // here; adopting it keeps each pane's menus on its own composer.
        self.adopt_composer_geometry();
        let geometry_session = self
            .view_session_id
            .as_ref()
            .map(|session_id| session_id.as_str().to_string());
        // The composer renders for the borrowed view, so every control on it —
        // the runtime cascade, the send gate and the auto-continue countdown —
        // reads that view's session. The sidebar selection names the focused
        // pane, which is not necessarily the pane being rendered.
        let selected_runtime = self.view_runtime_selection();
        let composer_draft = composer_input.read(cx).value();
        // `composer_attachments` retains deleted markers' metadata so textarea
        // undo can restore them; only attachments still present in the draft
        // occupy the surface or enable sending.
        let composer_attachments_empty = !self
            .composer_attachments
            .iter()
            .any(|attachment| attachment.range_in(composer_draft.as_str()).is_some());
        let can_send = self.view_session_id.is_some()
            && selected_runtime.is_some()
            && !self.agent_action_pending
            && (!composer_draft.trim().is_empty()
                || !composer_attachments_empty
                || self.is_project_composer_recording());
        let session_state = self.live_agent_session_state();
        // Auto-continue is *not* synced here. Syncing can start a completion
        // probe, and a probe is an asynchronous backend round trip whose answer
        // repaints the window. A session group renders a composer per pane, so
        // syncing from the render path re-entered that probe once per pane per
        // frame: the workbench never reached an idle frame, and the wasted work
        // grew with the number of panes. The probe is driven by the events that
        // can actually change its inputs — a session snapshot, an adopted
        // timeline, a preference toggle, a countdown tick, a submitted message —
        // and this surface only reads what they cached.
        let auto_continue_turn_status = self.view_session().and_then(|session| {
            self.cached_auto_continue_turn_status(&session.id, session.updated_at_ms)
        });
        let steering_dispatch_pending = self.view_session_id.as_ref().is_some_and(|session_id| {
            self.composer_queue_steering_dispatches
                .contains_key(session_id.as_str())
        });
        let continuation_available = !steering_dispatch_pending
            && auto_continue_turn_status.is_some_and(|status| {
                session_state.is_some_and(|state| {
                    agent_session_turn_requires_continuation(state, status.ended_normally)
                })
            });
        let auto_continue_enabled = self
            .view_session_id
            .as_ref()
            .is_some_and(|session_id| self.auto_continue_enabled(session_id));
        let auto_continue_remaining = self
            .view_session_id
            .as_ref()
            .and_then(|session_id| self.auto_continue_remaining_seconds(session_id));
        let continue_button_label = auto_continue_remaining.map_or_else(
            || locale::text("Continue", "继续", "繼續").to_string(),
            |remaining| auto_continue_countdown_label(self.resolved_locale(), remaining),
        );
        let auto_continue_toggle_session_id = self.view_session_id.clone();
        let live_turn_pending = self.live_turn_pending();
        let session_running = agent_turn_is_active(live_turn_pending, session_state);
        let generation_status = self.render_agent_generation_status(session_running, cx);
        let failover_prompt = self.render_failover_prompt(cx);
        let failover_notices = self.render_failover_notices(cx);
        let agent_readiness_banner = self.render_session_agent_readiness_banner(cx);
        // The turn has no deadline, so the reader needs to hear about silence
        // instead: this is the only surface that can ask what to do about it.
        let turn_stall_notice = self.render_turn_stall_notice(cx);
        // The cascade edits one selection, so pointing it at the chip the caret
        // is on turns the same controls into that collaborator's parameter
        // panel. No mode, no second widget: move the caret off the chip and the
        // next frame is the session's controls again.
        let delegation_subject = self.composer_delegation_subject(cx);
        let composer_runtime = self
            .composer_runtime_selection(cx)
            .or_else(|| selected_runtime.clone());
        // The catalog handle is shared and the projection memoized, so a group
        // workspace derives one projection per distinct selection per frame
        // instead of one per pane.
        let runtime_projection = composer_runtime.as_ref().and_then(|selection| {
            let catalog = self.runtime_catalog.clone()?;
            let projection = self.runtime_cascade_projection_for(&catalog, selection);
            Some((selection.clone(), catalog, projection))
        });
        // The composer's own column decides this, not the window. A split pane
        // can be narrower than the compact threshold while the window is wide,
        // and a window narrower than it can still hold a wide column; measuring
        // the window made the chips compact in one case and not the other.
        let composer_width = self
            .timeline_layout_width
            .unwrap_or(self.last_visibility.layout.viewport_width as f32);
        let compact_runtime_controls = composer_runtime_controls_are_compact(composer_width);
        let content_max_width = session_content_max_width(self.ui_state.session.content_width);
        // The composer shares the content spine with the timeline above it.
        let content_insets = self.session_content_insets();
        let is_dark = cx.theme().is_dark();
        let composer_background = composer_surface_fill(is_dark);
        // Whether the caret is sitting in this box right now. The pane flag says
        // which pane the keyboard belongs to; this one says the keyboard is in
        // the box, and it is the only focus there is in the single-session
        // column. A caret appearing is a state the edge has to answer for, or
        // the one control the reader is typing into looks exactly like a box
        // that is merely present.
        let composer_input_focused = composer_input.read(cx).focus_handle(cx).is_focused(window);
        let composer_collaboration = self.render_composer_collaboration(cx);
        let composer_plan = self.render_composer_plan(cx);
        let composer_forge_strip =
            self.render_composer_forge_strip(&composer_input, composer_draft.as_str(), cx);
        // The goal row rides the queued-message surface whenever that panel is
        // up; on its own it wears the same shell as the panel.
        let composer_queue_visible = self.view_session_id.as_ref().is_some_and(|session_id| {
            self.composer_queue
                .iter()
                .any(|message| &message.session_id == session_id)
        });
        let composer_goal_row = if composer_queue_visible {
            self.render_composer_goal_row(cx)
        } else {
            None
        };
        let composer_queue = self.render_composer_queue(composer_goal_row, cx);
        let composer_goal = if composer_queue_visible {
            None
        } else {
            self.render_composer_goal(cx)
        };
        let bot_custody_strip = self.render_bot_session_custody_strip(
            self.view_session_id.as_ref(),
            composer_queue.is_some() || composer_goal.is_some(),
            cx,
        );
        let phone_control_strip = self.render_active_phone_control_strip(
            self.view_session_id.as_ref(),
            composer_queue.is_some() || composer_goal.is_some() || bot_custody_strip.is_some(),
            cx,
        );
        // The reward of a won encounter rides this composer for as long as its
        // turn runs, on a lane the session page floats over the timeline rather
        // than on a row of the composer: the reserved strip used to shorten the
        // conversation by its own height, and it is now a layer, exactly like
        // the follow-the-agent button it shares the timeline's bottom with.
        // Only the composer that owns the keyboard carries it: a pane that
        // merely mirrors another session's timeline owns no turn for it to ride.
        let companion_focus = composer_input.read(cx).focus_handle(cx);
        let companion_reward = selected_runtime
            .as_ref()
            .and_then(|selection| crate::arena::reward_key(selection.agent_id.as_str()))
            .filter(|key| self.ui_state.arena.is_unlocked(key));
        // The duel this lane can open shows the same pace to beat as the home
        // page's: the best clear time is read here, where UI state lives, and
        // handed down through the lane.
        let companion_best = companion_reward.and_then(|key| self.ui_state.arena.best_time(key));
        let reduced_motion = motion::reduced_motion(cx);
        let composer_companion =
            if enabled && (!self.composer_skip_floating_companion || self.composer_expanded) {
                let (companion, companion_lane_mirror) = self.companion_slot_for_current_view(cx);
                crate::arena::companion_lane(
                    &companion,
                    &companion_lane_mirror,
                    companion_reward,
                    companion_best,
                    session_running,
                    Some(companion_focus),
                    reduced_motion,
                    cx,
                )
            } else {
                None
            };
        // The floating lane is anchored to the composer's own edge and keeps the
        // timeline's content spine, so it needs both the inset and the state the
        // row it replaces used to read from the composer's own box.
        let companion_inset = content_insets.horizontal;
        let composer_is_expanded = self.composer_expanded;
        let composer_extension_visible = composer_queue.is_some()
            || composer_goal.is_some()
            || bot_custody_strip.is_some()
            || phone_control_strip.is_some()
            || turn_stall_notice.is_some();
        // Which of the two densities this frame draws.
        //
        // It is a property of the content, not of the window or the split, so it
        // reads the same in the single-session column and in every pane of a
        // group workspace. Anything that adds a row to the surface — an
        // attachment, a queued message, a plan, a goal, a continuation prompt, a
        // failure — asks for the full box, because those rows have nowhere to go
        // on a one-line bar.
        // Only a draft with no characters at all is the empty case. A draft
        // of newlines is not: it has rows, and those rows ask for the box.
        let composer_draft_is_empty = composer_draft.is_empty();
        let session_uninitialized = self.selected_session_runtime_uninitialized();
        // The density reads the draft at the width the ONE-LINE bar gives its
        // input: the width this pane's bar actually painted last frame, and the
        // estimate from the pane's column for a composer that has not painted
        // one yet. Reading the live input instead made a draft at the wrap
        // boundary count two rows in the bar and one in the box, and the
        // surface bounced between the densities on every frame.
        let composer_surface_width = timeline_content_width(
            Some(composer_width),
            content_max_width,
            content_insets.horizontal,
        );
        let composer_slim_width = composer_slim_input_width(
            composer_surface_width,
            composer_slim_runtime_control_width(
                compact_runtime_controls,
                runtime_projection.is_some(),
                session_uninitialized,
            ),
            self.composer_geometry.slim_input_width,
        );
        // The textarea draws at the component's Medium input size: 0.875rem.
        let composer_probe_font = window.text_style().font();
        let composer_probe_font_size = f32::from(window.rem_size()) * 0.875;
        let composer_agent_identities = self.composer_agent_token_identities();
        let composer_density_rows = composer_draft_wrapped_rows(
            &mut self.composer_density_probe,
            &composer_input,
            composer_draft.as_str(),
            composer_slim_width,
            (composer_probe_font.clone(), composer_probe_font_size),
            &composer_agent_identities,
            cx,
        );
        let composer_input_composing = composer_input.read(cx).is_composing();
        let active_predicted_input = self.active_predicted_session_input();
        let predicted_placeholder_slim =
            if composer_draft_is_empty && let Some(prediction) = active_predicted_input.as_ref() {
                Some(layout_predicted_input_placeholder(
                    &prediction.text,
                    (composer_slim_width - COMPOSER_INPUT_TEXT_INSET).max(120.0),
                    &composer_probe_font,
                    composer_probe_font_size,
                    window,
                    cx,
                ))
            } else {
                None
            };
        let predicted_placeholder_slim_rows = predicted_placeholder_slim
            .as_ref()
            .map_or(1, |layout| layout.total_rows);
        let composer_density = composer_density(
            composer_density_rows.max(predicted_placeholder_slim_rows),
            composer_draft_is_empty && predicted_placeholder_slim_rows <= 1,
            composer_attachments_empty,
            self.composer_expanded,
        );
        let composer_is_slim = composer_density == ComposerDensity::Slim;
        let active_draft_preview = if composer_draft_is_empty {
            self.view_session_id
                .as_ref()
                .and_then(|sid| {
                    self.active_prompt_draft_preview(&PromptDraftTarget::Session(sid.clone()))
                })
                .map(ToString::to_string)
        } else {
            None
        };
        let (desired_placeholder, placeholder_rows, predicted_tab_hint_pos) =
            if let Some(preview_text) = active_draft_preview {
                // Keep the Composer's current density stable while hovering draft
                // rows so the surface never bounces under the anchored popover.
                let display = if composer_is_slim {
                    preview_text
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ")
                } else {
                    let composer_full_width = composer_full_input_width(
                        composer_surface_width,
                        self.composer_geometry.full_input_width,
                    );
                    layout_predicted_input_placeholder(
                        &preview_text,
                        (composer_full_width - COMPOSER_INPUT_TEXT_INSET).max(120.0),
                        &composer_probe_font,
                        composer_probe_font_size,
                        window,
                        cx,
                    )
                    .wrapped_text
                };
                (SharedString::from(display), 1, None)
            } else if let Some(prediction) = active_predicted_input.as_ref() {
                let layout = if composer_is_slim {
                    predicted_placeholder_slim.unwrap_or_else(|| {
                        layout_predicted_input_placeholder(
                            &prediction.text,
                            (composer_slim_width - COMPOSER_INPUT_TEXT_INSET).max(120.0),
                            &composer_probe_font,
                            composer_probe_font_size,
                            window,
                            cx,
                        )
                    })
                } else {
                    let composer_full_width = composer_full_input_width(
                        composer_surface_width,
                        self.composer_geometry.full_input_width,
                    );
                    layout_predicted_input_placeholder(
                        &prediction.text,
                        (composer_full_width - COMPOSER_INPUT_TEXT_INSET).max(120.0),
                        &composer_probe_font,
                        composer_probe_font_size,
                        window,
                        cx,
                    )
                };
                let tab_hint_pos = if composer_draft_is_empty
                    && !composer_input_composing
                    && (composer_is_expanded || layout.icon_row < COMPOSER_INPUT_MAX_ROWS)
                {
                    let input_px = f32::from(gpui_component::Size::Medium.input_px());
                    let input_py = f32::from(gpui_component::Size::Medium.input_py());
                    let line_height = f32::from(window.rem_size()) * 1.25;
                    let icon_x = input_px + layout.icon_rel_x;
                    let icon_y = input_py
                        + (layout.icon_row as f32) * line_height
                        + ((line_height - PREDICTED_INPUT_TAB_ICON_SIZE) * 0.5).max(0.0);
                    Some((icon_x, icon_y))
                } else {
                    None
                };
                (
                    SharedString::from(layout.wrapped_text),
                    layout.total_rows,
                    tab_hint_pos,
                )
            } else if let Some(bot_hint) = self
                .view_session_id
                .as_ref()
                .and_then(|sid| self.bot_managed_composer_placeholder(sid))
            {
                (SharedString::from(bot_hint), 1, None)
            } else {
                (SharedString::from(self.strings().message_agent), 1, None)
            };
        if self.composer_applied_placeholder != desired_placeholder {
            let placeholder = desired_placeholder.clone();
            composer_input.update(cx, |input, cx| {
                input.set_placeholder(placeholder, window, cx);
            });
            self.composer_applied_placeholder = desired_placeholder;
        }
        // The surface's height still follows the input's own wrapped rows: the
        // box it reserves has to fit the rows the painted input actually draws
        // (or the wrapped predicted follow-up placeholder while the draft is
        // still empty).
        let composer_rows = if composer_draft_is_empty {
            placeholder_rows
        } else {
            let input = composer_input.read(cx);
            composer_wrapped_rows(input, composer_draft.as_str())
        };
        // The surface's attach and expand controls answer the pointer the way
        // the footer's instruments do: a step darker at rest, the foreground's
        // ink under it. Both densities share one fade key per control, so a
        // draft that flips density under the pointer keeps the highlight it had
        // instead of losing it with the rebuilt button.
        let attach_hover_key = COMPOSER_ATTACH_HOVER_KEY;
        let attach_ink = composer_instrument_ink(
            motion::hover_t(attach_hover_key),
            COMPOSER_ROW_INSTRUMENT_REST_INK,
            cx,
        );
        let attach_icon_t = if self.agent_action_pending {
            0.0
        } else {
            motion::icon_hover_t(attach_hover_key)
        };
        let expand_hover_key = COMPOSER_EXPAND_HOVER_KEY;
        let expand_ink = composer_instrument_ink(
            motion::hover_t(expand_hover_key),
            COMPOSER_ROW_INSTRUMENT_REST_INK,
            cx,
        );
        let expand_icon_t = motion::icon_hover_t(expand_hover_key);
        // The surface's height glides to the height its content asks for. The
        // decision above commits the final layout at once — the caret and the
        // draft survive — while the box the reader sees sweeps between the
        // one-line bar and the growing multi-row box over one short ease-out.
        // A session switch snaps: the borrowed view is another draft, and
        // morphing between two sessions' heights would animate a change the
        // reader made by navigating, not by typing.
        let composer_surface_target = composer_surface_height(composer_density, composer_rows);
        let composer_morph_key = composer_surface_morph_key(
            self.view_session_id
                .as_ref()
                .map(|session_id| session_id.as_str()),
        );
        let composer_morph_snap = motion::reduced_motion(cx)
            || self.composer_expanded
            || self.composer_surface_session.as_ref() != self.view_session_id.as_ref();
        self.composer_surface_session = self.view_session_id.clone();
        let composer_surface_height_now = motion::resolve_height(
            &composer_morph_key,
            composer_surface_target,
            composer_morph_snap,
            cx.entity_id(),
        );
        // How settled the committed density is (0..1): 1 when the box rests
        // at its target, less while the glide is still travelling. The chrome
        // that differs between the two densities — the corner radius — rides
        // the same progress so nothing snaps mid-morph.
        let composer_density_span = (composer_surface_height(ComposerDensity::Full, 2)
            - COMPOSER_SLIM_SURFACE_HEIGHT)
            .max(1.0);
        let composer_density_settle = (1.0
            - (composer_surface_target - composer_surface_height_now).abs()
                / composer_density_span)
            .clamp(0.0, 1.0);
        let composer_surface_radius = if composer_is_slim {
            motion::lerp(
                COMPOSER_SURFACE_RADIUS,
                COMPOSER_SLIM_SURFACE_RADIUS,
                composer_density_settle,
            )
        } else {
            motion::lerp(
                COMPOSER_SLIM_SURFACE_RADIUS,
                COMPOSER_SURFACE_RADIUS,
                composer_density_settle,
            )
        };
        let input_geometry_entity = cx.weak_entity();
        let surface_geometry_entity = cx.weak_entity();
        let (runtime_controls_cascade, runtime_controls_other) = self
            .render_composer_runtime_controls(
                runtime_projection,
                session_uninitialized,
                compact_runtime_controls,
                cx,
            );
        // The cascade seats on exactly one of the two layouts, so the branch
        // that mounts it takes it out of the slot.
        let mut runtime_controls_cascade = Some(runtime_controls_cascade);
        // The slim bar closes its row with the disc the bar is built around,
        // while the full box seats a 32px action that matches the corner
        // button above.
        let primary_action_size = if composer_is_slim {
            COMPOSER_SLIM_PRIMARY_ACTION_SIZE
        } else {
            32.0
        };
        let action_session_id = self.view_session_id.clone();
        let primary_action = self.render_composer_primary_action(
            action_session_id.clone(),
            primary_action_size,
            session_running,
            can_send,
            enabled,
            live_turn_pending,
            composer_background,
            cx,
        );
        // The send/stop action seats on exactly one of the two layouts — the
        // slim bar's own row or the full box's control row — so the branch
        // that mounts it takes it out of the slot.
        let mut primary_action = Some(primary_action);
        // The prompt rephraser's wand sits right after the attachment button in
        // either density, taking the seat size of the row it lands on and
        // anchoring leftwards from the slim row or rightwards from the full
        // box's left-side cluster. Its Undo pill rides above the surface, so it
        // never chooses the density.
        let mut rephrase_control = Some(self.render_composer_rephrase_control(
            if composer_is_slim {
                COMPOSER_SLIM_ROW_CONTROL_SIZE
            } else {
                primary_action_size
            },
            if composer_is_slim {
                Anchor::BottomRight
            } else {
                Anchor::BottomLeft
            },
            composer_draft.as_str(),
            enabled,
            cx,
        ));
        let mut speech_control = Some(self.render_composer_speech_control(
            if composer_is_slim {
                COMPOSER_SLIM_ROW_CONTROL_SIZE
            } else {
                primary_action_size
            },
            enabled,
            cx,
        ));
        let rephrase_undo = self.render_composer_rephrase_undo(enabled, cx);
        v_flex()
            .id("agent-composer")
            .relative()
            .w_full()
            .min_w_0()
            .flex_none()
            .when(!enabled, |this| this.opacity(0.55))
            .when(self.composer_expanded, |this| this.flex_1().min_h_0())
            .gap_2()
            .items_center()
            .px(px(content_insets.horizontal))
            .py_2()
            .when(self.composer_expanded, |this| this.pt_4())
            .on_drop(cx.listener({
                let drop_session_id = action_session_id.clone();
                move |this, paths: &ExternalPaths, window, cx| {
                    this.with_session_view_for_render(drop_session_id.as_ref(), |this| {
                        this.add_composer_paths(paths, window, cx)
                    });
                    this.notify_composer_view(drop_session_id.as_ref(), cx);
                }
            }))
            .on_drop(cx.listener({
                let drop_session_id = action_session_id.clone();
                move |this, drag: &FileRowDrag, window, cx| {
                    let paths: Vec<&str> = if drag.paths.is_empty() {
                        vec![drag.path.as_str()]
                    } else {
                        drag.paths.iter().map(String::as_str).collect()
                    };
                    let mentions = paths
                        .into_iter()
                        .filter(|p| !p.is_empty())
                        .map(|p| {
                            if p.contains(' ') {
                                format!("@\"{p}\"")
                            } else {
                                format!("@{p}")
                            }
                        })
                        .collect::<Vec<_>>()
                        .join(" ");
                    if !mentions.is_empty() {
                        this.with_session_view_for_render(drop_session_id.as_ref(), |this| {
                            this.insert_composer_text_reference(mentions, true, window, cx);
                        });
                        this.notify_composer_view(drop_session_id.as_ref(), cx);
                    }
                }
            }))
            .when_some(composer_companion, |this, companion| {
                let lane = div()
                    .w_full()
                    .min_w_0()
                    .when_some(content_max_width, |this, max_width| this.max_w(px(max_width)))
                    .child(companion);
                // An expanded composer owns the whole page, so there is no
                // timeline left to float over and the lane keeps its own row.
                if composer_is_expanded {
                    return this.child(lane);
                }
                // Otherwise the lane is a layer over the timeline rather than a
                // row of the composer: anchored to the composer's own top edge,
                // it costs the conversation no height, and it is painted with
                // the composer — which the workbench stacks after the timeline
                // and its follow-the-agent button — so it rides over that
                // button instead of being pushed aside by it.
                this.child(
                    div()
                        .id("composer-companion-floats")
                        .debug_selector(|| "composer-companion-floats".into())
                        .absolute()
                        .bottom_full()
                        .left_0()
                        .right_0()
                        // The lane keeps the timeline's own content spine.
                        .px(px(companion_inset))
                        .flex()
                        .justify_center()
                        .child(lane),
                )
            })
            .when_some(self.agent_error.clone(), |this, error| {
                this.child(
                    h_flex()
                        .w_full()
                        .when_some(content_max_width, |this, max_width| {
                            this.max_w(px(max_width))
                        })
                        .min_h(px(42.0))
                        .items_center()
                        .gap_2()
                        .rounded_lg()
                        .border_1()
                        .border_color(cx.theme().danger.opacity(0.45))
                        .bg(cx.theme().danger.opacity(0.06))
                        .px_3()
                        .py_2()
                        .child(
                            Icon::new(IconName::TriangleAlert)
                                .small()
                                .text_color(cx.theme().danger),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .text_xs()
                                .child(locale::localize_error_message(&error)),
                        )
                        .child(
                            Button::new("dismiss-agent-error")
                                .xsmall()
                                .ghost()
                                .compact()
                                .size(px(28.0))
                                .icon(IconName::Close)
                                .tooltip(locale::text(
                                    "Dismiss error",
                                    "关闭错误提示",
                                    "關閉錯誤提示",
                                ))
                                .on_click(cx.listener({
                                    let dismiss_session_id = action_session_id.clone();
                                    move |this, _, _, cx| {
                                        this.with_session_view_for_render(
                                            dismiss_session_id.as_ref(),
                                            |this| {
                                                this.agent_error = None;
                                            },
                                        );
                                        cx.notify();
                                    }
                                })),
                        ),
                )
            })
            .when(continuation_available, |this| {
                this.child(self.render_composer_continuation_bar(
                    content_max_width,
                    auto_continue_toggle_session_id,
                    auto_continue_enabled,
                    auto_continue_remaining,
                    continue_button_label,
                    live_turn_pending,
                    action_session_id.clone(),
                    cx,
                ))
            })
            .when_some(self.render_submission_statuses(cx), |this, statuses| {
                this.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .when_some(content_max_width, |this, max_width| {
                            this.max_w(px(max_width))
                        })
                        .child(statuses),
                )
            })
            .child({
                let docked_pending_approval = self.render_docked_pending_approval(cx);
                let secondary_tray_count = [
                    failover_notices.is_some(),
                    failover_prompt.is_some(),
                    agent_readiness_banner.is_some(),
                    turn_stall_notice.is_some(),
                    composer_collaboration.is_some(),
                    composer_plan.is_some(),
                    composer_forge_strip.is_some(),
                    composer_queue.is_some(),
                    composer_goal.is_some(),
                    bot_custody_strip.is_some(),
                    phone_control_strip.is_some(),
                ]
                .into_iter()
                .filter(|present| *present)
                .count();
                let tray_collapsible = secondary_tray_count >= 2;
                let tray_collapsed = tray_collapsible && self.composer_run_tray_collapsed;
                let tray_summary = match locale::current_locale() {
                    locale::ResolvedLocale::ZhCn => {
                        format!("{secondary_tray_count} 项运行状态与排队信息")
                    }
                    locale::ResolvedLocale::ZhTw => {
                        format!("{secondary_tray_count} 項執行狀態與佇列資訊")
                    }
                    _ => format!("{secondary_tray_count} active run items"),
                };
                v_flex()
                    .w_full()
                    .when_some(content_max_width, |this, max_width| {
                        this.max_w(px(max_width))
                    })
                    .min_w_0()
                    .when(self.composer_expanded, |this| this.flex_1().min_h_0())
                    .when_some(generation_status, |this, status| {
                        this.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .pb_2()
                                .child(status),
                        )
                    })
                    // The rephraser's Undo rides above the docked trays (queue,
                    // goal, phone strip), which sit flush on the surface, and
                    // stays visible even when the run trays are collapsed.
                    .when_some(rephrase_undo, |this, undo| {
                        this.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .px(px(COMPOSER_QUEUE_HORIZONTAL_INSET))
                                .pb_2()
                                .child(undo),
                        )
                    })
                    .when(tray_collapsible, |this| {
                        this.child(
                            h_flex()
                                .id("composer-run-tray-toggle")
                                .w_full()
                                .min_w_0()
                                .items_center()
                                .justify_between()
                                .px(px(COMPOSER_QUEUE_HORIZONTAL_INSET))
                                .pb_1p5()
                                .child(
                                    Button::new("composer-run-tray-collapse")
                                        .xsmall()
                                        .ghost()
                                        .compact()
                                        .label(tray_summary)
                                        .icon(if tray_collapsed {
                                            IconName::ChevronUp
                                        } else {
                                            IconName::ChevronDown
                                        })
                                        .on_click(cx.listener({
                                            let tray_session_id = action_session_id.clone();
                                            move |this, _, _, cx| {
                                                this.with_session_view_for_render(
                                                    tray_session_id.as_ref(),
                                                    |this| {
                                                        this.composer_run_tray_collapsed =
                                                            !this.composer_run_tray_collapsed;
                                                    },
                                                );
                                                this.notify_composer_view(
                                                    tray_session_id.as_ref(),
                                                    cx,
                                                );
                                                cx.notify();
                                            }
                                        })),
                                ),
                        )
                    })
                    .when(!tray_collapsed, |this| {
                        this.when_some(failover_notices, |this, notices| {
                            this.child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .px(px(COMPOSER_QUEUE_HORIZONTAL_INSET))
                                    .pb_2()
                                    .child(notices),
                            )
                        })
                        .when_some(failover_prompt, |this, prompt| {
                            this.child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .px(px(COMPOSER_QUEUE_HORIZONTAL_INSET))
                                    .pb_2()
                                    .child(prompt),
                            )
                        })
                        .when_some(agent_readiness_banner, |this, banner| {
                            this.child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .px(px(COMPOSER_QUEUE_HORIZONTAL_INSET))
                                    .pb_2()
                                    .child(banner),
                            )
                        })
                        .when_some(turn_stall_notice, |this, notice| {
                            this.child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .px(px(COMPOSER_QUEUE_HORIZONTAL_INSET))
                                    .pb_2()
                                    .child(notice),
                            )
                        })
                        .when_some(composer_collaboration, |this, collaboration| {
                            this.child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .px(px(COMPOSER_QUEUE_HORIZONTAL_INSET))
                                    .pb_2()
                                    .child(collaboration),
                            )
                        })
                        .when_some(composer_plan, |this, plan| {
                            this.child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .px(px(COMPOSER_QUEUE_HORIZONTAL_INSET))
                                    .pb_2()
                                    .child(plan),
                            )
                        })
                        .when_some(composer_forge_strip, |this, strip| {
                            this.child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .px(px(COMPOSER_QUEUE_HORIZONTAL_INSET))
                                    .pb_2()
                                    .child(strip),
                            )
                        })
                        .when_some(composer_queue, |this, queue| {
                            this.child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .px(px(COMPOSER_QUEUE_HORIZONTAL_INSET))
                                    .child(queue),
                            )
                        })
                        .when_some(composer_goal, |this, goal| {
                            this.child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .px(px(COMPOSER_QUEUE_HORIZONTAL_INSET))
                                    .child(goal),
                            )
                        })
                        .when_some(bot_custody_strip, |this, strip| {
                            this.child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .px(px(COMPOSER_QUEUE_HORIZONTAL_INSET))
                                    .child(strip),
                            )
                        })
                        .when_some(phone_control_strip, |this, strip| {
                            this.child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .px(px(COMPOSER_QUEUE_HORIZONTAL_INSET))
                                    .child(strip),
                            )
                        })
                    })
                    .when_some(docked_pending_approval, |this, approval| {
                        this.child(approval)
                    })
                    .child(
                        v_flex()
                            .relative()
                            .w_full()
                            .min_w_0()
                            .when(self.composer_expanded, |this| {
                                this.flex_1().min_h(px(240.0))
                            })
                            .child(
                                v_flex()
                                    .w_full()
                                    .min_w_0()
                                    // The surface paints the morphed height while the
                                    // density decision has already committed its final
                                    // layout: the box sweeps between the one-line bar
                                    // and the growing multi-row box, and the caret and
                                    // draft inside it never remount. Both densities
                                    // read the same border, fill and shadow.
                                    .h(px(composer_surface_height_now))
                                    .overflow_hidden()
                                    .when(self.composer_expanded, |this| {
                                        this.h_auto().flex_1().min_h(px(240.0))
                                    })
                                    .rounded(px(composer_surface_radius))
                                    .border_1()
                                    // The focused pane's composer is where that pane
                                    // says it holds the keyboard: the box wears the
                                    // focus ring every focused control wears, while the
                                    // pane frame stays quiet. In the single-session
                                    // column there is no pane to mark, so the caret in
                                    // the box is what lights the edge.
                                    .border_color(
                                        crate::plugin_theme_visuals::composer_border_override(
                                            is_dark,
                                            pane_focused || composer_input_focused,
                                            composer_surface_border(
                                                is_dark,
                                                pane_focused,
                                                composer_input_focused,
                                                cx,
                                            ),
                                        ),
                                    )
                                    .bg(composer_background)
                                    .map(|this| {
                                        if let Some(glow) =
                                            crate::plugin_theme_visuals::composer_glow_shadows(
                                                is_dark,
                                                pane_focused || composer_input_focused,
                                            )
                                        {
                                            this.shadow(glow)
                                        } else if composer_extension_visible {
                                            this.shadow(vec![
                                                gpui::BoxShadow::new(
                                                    px(0.0),
                                                    px(-2.0),
                                                    cx.theme().foreground.opacity(if is_dark {
                                                        0.075
                                                    } else {
                                                        0.055
                                                    }),
                                                )
                                                .blur_radius(px(6.0)),
                                                gpui::BoxShadow::new(
                                                    px(0.0),
                                                    px(6.0),
                                                    gpui::black().opacity(if is_dark {
                                                        0.18
                                                    } else {
                                                        0.08
                                                    }),
                                                )
                                                .blur_radius(px(18.0)),
                                            ])
                                        } else if is_dark {
                                            this.shadow_lg()
                                        } else {
                                            this.shadow_sm()
                                        }
                                    })
                            .on_prepaint({
                                let surface_session = geometry_session.clone();
                                let surface_morph_key = composer_morph_key.clone();
                                move |bounds, _, cx| {
                                    let _ = surface_geometry_entity.update(cx, |this, cx| {
                                        let changed = this.record_composer_geometry(
                                            surface_session.as_deref(),
                                            |geometry| geometry.surface_bounds = Some(bounds),
                                        );
                                        if composer_measurement_wants_repaint(
                                            changed,
                                            &surface_morph_key,
                                        ) {
                                            cx.notify();
                                        }
                                    });
                                }
                            })
                            .child(
                                h_flex()
                                    .w_full()
                                    .min_w_0()
                                    // The slim bar is ONE row: the input line and
                                    // every control share it, vertically centred.
                                    // The full box aligns the text to the top of
                                    // the rows it reserves and keeps its control
                                    // row underneath.
                                    .map(|this| {
                                        if composer_is_slim {
                                            this.flex_1()
                                                .items_center()
                                                .px(px(COMPOSER_SLIM_HORIZONTAL_PADDING))
                                                .py(px(COMPOSER_SLIM_ROW_VERTICAL_PADDING))
                                        } else {
                                            // The trailing column is taller than
                                            // two text rows, so the row reserves
                                            // its height; the input stretches to
                                            // meet it rather than leaving a band
                                            // of dead space under a short draft.
                                            this.min_h(px(COMPOSER_FULL_INPUT_ROW_MIN_HEIGHT))
                                                .flex_1()
                                                .items_start()
                                                .px_3()
                                                .pt_3()
                                                .pb_1()
                                        }
                                    })
                                    .gap_2()
                                    .child(
                                        div()
                                            .relative()
                                            .min_w_0()
                                            .min_h(px(if composer_is_slim {
                                                COMPOSER_SLIM_TEXT_AREA_MIN_HEIGHT
                                            } else {
                                                ACTIVE_COMPOSER_TEXT_AREA_MIN_HEIGHT
                                            }))
                                            .flex_1()
                                            // The expanded composer is a fullscreen
                                            // input: the slot stretches and the
                                            // textarea fills it, instead of stopping
                                            // at the auto-grow row cap. The full box
                                            // stretches too, so the empty rows below a
                                            // short draft are still the input: a press
                                            // there places the caret.
                                            .when(!composer_is_slim, |this| {
                                                this.self_stretch()
                                            })
                                            .on_prepaint({
                                                let input_session = geometry_session.clone();
                                                let input_morph_key = composer_morph_key.clone();
                                                let input_is_slim = composer_is_slim;
                                                let input_surface_width = composer_surface_width;
                                                move |bounds, _, cx| {
                                                    let _ = input_geometry_entity.update(
                                                        cx,
                                                        |this, cx| {
                                                            let changed = this
                                                                .record_composer_geometry(
                                                                    input_session.as_deref(),
                                                                    |geometry| {
                                                                        geometry.input_bounds =
                                                                            Some(bounds);
                                                                        // Only the bar's own
                                                                        // measurement feeds the
                                                                        // density probe: the full
                                                                        // box's input is wider, and
                                                                        // reading it would flip the
                                                                        // answer back to the bar.
                                                                        let input_width =
                                                                            f32::from(
                                                                                bounds
                                                                                    .size
                                                                                    .width,
                                                                            );
                                                                        if input_is_slim {
                                                                            geometry.slim_input_width =
                                                                                Some((
                                                                                    input_surface_width,
                                                                                    input_width,
                                                                                ));
                                                                        } else {
                                                                            geometry.full_input_width =
                                                                                Some((
                                                                                    input_surface_width,
                                                                                    input_width,
                                                                                ));
                                                                        }
                                                                    },
                                                                );
                                                            if composer_measurement_wants_repaint(
                                                                changed,
                                                                &input_morph_key,
                                                            ) {
                                                                cx.notify();
                                                            }
                                                        },
                                                    );
                                                }
                                            })
                                            .on_key_up(cx.listener({
                                                let textarea_session_id =
                                                    action_session_id.clone();
                                                move |this, _, _window, cx| {
                                                    // Moving the caret into a token only
                                                    // keeps an open popup in step; opening
                                                    // one is reserved for typing.
                                                    this.with_session_view_for_render(
                                                        textarea_session_id.as_ref(),
                                                        |this| {
                                                            this.refresh_active_suggestions(
                                                                ComposerTarget::Session,
                                                                cx,
                                                            )
                                                        },
                                                    )
                                                }
                                            }))
                                            .on_mouse_up(
                                                MouseButton::Left,
                                                cx.listener({
                                                    let textarea_session_id =
                                                        action_session_id.clone();
                                                    move |this, _, _, cx| {
                                                        this.with_session_view_for_render(
                                                            textarea_session_id.as_ref(),
                                                            |this| {
                                                                this.refresh_active_suggestions(
                                                                    ComposerTarget::Session,
                                                                    cx,
                                                                )
                                                            },
                                                        )
                                                    }
                                                }),
                                            )
                                            .capture_action(cx.listener({
                                                let textarea_session_id =
                                                    action_session_id.clone();
                                                move |this, _: &InputBackspace, window, cx| {
                                                    this.with_session_view_for_render(
                                                        textarea_session_id.as_ref(),
                                                        |this| {
                                                            this.capture_composer_backspace_action(
                                                                window, cx,
                                                            )
                                                        },
                                                    )
                                                }
                                            }))
                                            .capture_action(cx.listener({
                                                let textarea_session_id =
                                                    action_session_id.clone();
                                                move |this, _: &InputDelete, window, cx| {
                                                    this.with_session_view_for_render(
                                                        textarea_session_id.as_ref(),
                                                        |this| {
                                                            this.capture_inline_attachment_edit(
                                                                InlineAttachmentEdit::Delete,
                                                                false,
                                                                window,
                                                                cx,
                                                            )
                                                        },
                                                    )
                                                }
                                            }))
                                            .capture_action(cx.listener({
                                                let textarea_session_id =
                                                    action_session_id.clone();
                                                move |this, _: &InputMoveLeft, window, cx| {
                                                    this.with_session_view_for_render(
                                                        textarea_session_id.as_ref(),
                                                        |this| {
                                                            if this
                                                                .capture_composer_delegation_action(
                                                                    ComposerTarget::Session,
                                                                    false,
                                                                    cx,
                                                                )
                                                            {
                                                                cx.stop_propagation();
                                                                return;
                                                            }
                                                            if this.capture_composer_suggestion_tab(
                                                                ComposerTarget::Session,
                                                                false,
                                                                cx,
                                                            ) {
                                                                cx.stop_propagation();
                                                                return;
                                                            }
                                                            this.capture_inline_attachment_edit(
                                                                InlineAttachmentEdit::Left,
                                                                false,
                                                                window,
                                                                cx,
                                                            )
                                                        },
                                                    )
                                                }
                                            }))
                                            .capture_action(cx.listener({
                                                let textarea_session_id =
                                                    action_session_id.clone();
                                                move |this, _: &InputMoveRight, window, cx| {
                                                    this.with_session_view_for_render(
                                                        textarea_session_id.as_ref(),
                                                        |this| {
                                                            if this
                                                                .capture_composer_delegation_action(
                                                                    ComposerTarget::Session,
                                                                    true,
                                                                    cx,
                                                                )
                                                            {
                                                                cx.stop_propagation();
                                                                return;
                                                            }
                                                            if this.capture_composer_suggestion_tab(
                                                                ComposerTarget::Session,
                                                                true,
                                                                cx,
                                                            ) {
                                                                cx.stop_propagation();
                                                                return;
                                                            }
                                                            this.capture_inline_attachment_edit(
                                                                InlineAttachmentEdit::Right,
                                                                false,
                                                                window,
                                                                cx,
                                                            )
                                                        },
                                                    )
                                                }
                                            }))
                                            .capture_action(cx.listener({
                                                let textarea_session_id =
                                                    action_session_id.clone();
                                                move |this, _: &InputCopy, window, cx| {
                                                    this.with_session_view_for_render(
                                                        textarea_session_id.as_ref(),
                                                        |this| {
                                                            this.capture_composer_copy(
                                                                false, window, cx,
                                                            )
                                                        },
                                                    )
                                                }
                                            }))
                                            .capture_action(cx.listener({
                                                let textarea_session_id =
                                                    action_session_id.clone();
                                                move |this, _: &InputPaste, window, cx| {
                                                    this.with_session_view_for_render(
                                                        textarea_session_id.as_ref(),
                                                        |this| {
                                                            this.capture_composer_paste(
                                                                false, window, cx,
                                                            )
                                                        },
                                                    )
                                                }
                                            }))
                                            .capture_action(cx.listener({
                                                let textarea_session_id =
                                                    action_session_id.clone();
                                                move |this, _: &InputMoveUp, window, cx| {
                                                    this.with_session_view_for_render(
                                                        textarea_session_id.as_ref(),
                                                        |this| {
                                                            this.capture_composer_arrow_action(
                                                                ComposerSuggestionAction::Previous,
                                                                window,
                                                                cx,
                                                            )
                                                        },
                                                    )
                                                }
                                            }))
                                            .capture_action(cx.listener({
                                                let textarea_session_id =
                                                    action_session_id.clone();
                                                move |this, _: &InputMoveDown, window, cx| {
                                                    this.with_session_view_for_render(
                                                        textarea_session_id.as_ref(),
                                                        |this| {
                                                            this.capture_composer_arrow_action(
                                                                ComposerSuggestionAction::Next,
                                                                window,
                                                                cx,
                                                            )
                                                        },
                                                    )
                                                }
                                            }))
                                            .capture_action(cx.listener({
                                                let textarea_session_id =
                                                    action_session_id.clone();
                                                move |this, _: &InputIndentInline, window, cx| {
                                                    this.with_session_view_for_render(
                                                        textarea_session_id.as_ref(),
                                                        |this| {
                                                            this.capture_composer_tab_action(
                                                                window, cx,
                                                            )
                                                        },
                                                    )
                                                }
                                            }))
                                            .capture_action(cx.listener({
                                                let textarea_session_id =
                                                    action_session_id.clone();
                                                move |this, _: &InputEnter, window, cx| {
                                                    this.with_session_view_for_render(
                                                        textarea_session_id.as_ref(),
                                                        |this| {
                                                            this.capture_composer_suggestion_action(
                                                                ComposerTarget::Session,
                                                                ComposerSuggestionAction::Apply,
                                                                window,
                                                                cx,
                                                            )
                                                        },
                                                    )
                                                }
                                            }))
                                            .capture_action(cx.listener({
                                                let textarea_session_id =
                                                    action_session_id.clone();
                                                move |this, _: &InputEscape, window, cx| {
                                                    this.with_session_view_for_render(
                                                        textarea_session_id.as_ref(),
                                                        |this| {
                                                            this.capture_composer_escape_action(
                                                                window, cx,
                                                            )
                                                        },
                                                    )
                                                }
                                            }))
                                            .child(
                                                Textarea::new(&composer_input)
                                                    .token({
                                                        let agents = composer_agent_identities;
                                                        let bots = self.composer_bot_token_avatars();
                                                        let active = self.delegation_chip_range_for(
                                                            ComposerTarget::Session,
                                                            cx,
                                                        );
                                                        move |context, _, cx| {
                                                            render_composer_inline_token(
                                                                context,
                                                                &agents,
                                                                &bots,
                                                                active.clone(),
                                                                cx,
                                                            )
                                                        }
                                                    })
                                                    .appearance(false)
                                                    // Read-only, not disabled: a
                                                    // disabled input swallows
                                                    // the press that focuses its
                                                    // pane, so the click that
                                                    // gave a pane the keyboard
                                                    // left its caret behind and
                                                    // the next one was needed to
                                                    // actually type. Read-only
                                                    // keeps the press, the click
                                                    // focuses the textarea, and
                                                    // the pane is writable again
                                                    // by the time the next frame
                                                    // renders it.
                                                    .readonly(!enabled)
                                                    // The full box reserves the
                                                    // trailing column's height for
                                                    // its input; the editor owns the
                                                    // whole band so a press below the
                                                    // last line still places the caret.
                                                    .when(!composer_is_slim, |this| this.h_full())
                                                    .on_token_click(cx.listener({
                                                        let token_session_id =
                                                            action_session_id.clone();
                                                        move |this,
                                                              event: &InlineTokenClickEvent,
                                                              window,
                                                              cx| {
                                                            this.with_session_view_for_render(
                                                                token_session_id.as_ref(),
                                                                |this| {
                                                                    this.open_composer_token_reference(
                                                                        event.token().id(),
                                                                        window,
                                                                        cx,
                                                                    );
                                                                },
                                                            );
                                                        }
                                                    })),
                                            )
                                            .when_some(
                                                predicted_tab_hint_pos,
                                                |this, (icon_x, icon_y)| {
                                                    this.child(
                                                        div()
                                                            .absolute()
                                                            .left(px(icon_x))
                                                            .top(px(icon_y))
                                                            .size(px(
                                                                PREDICTED_INPUT_TAB_ICON_SIZE,
                                                            ))
                                                            .flex()
                                                            .items_center()
                                                            .justify_center()
                                                            .child(
                                                                Icon::default()
                                                                    .path(
                                                                        PREDICTED_INPUT_TAB_ICON_PATH,
                                                                    )
                                                                    .size(px(
                                                                        PREDICTED_INPUT_TAB_ICON_SIZE,
                                                                    ))
                                                                    .text_color(
                                                                        cx.theme().muted_foreground,
                                                                    ),
                                                            ),
                                                    )
                                                },
                                            )
                                    )
                                    // The two densities seat their controls
                                    // differently, and neither carries the
                                    // schedule or the terminal any more: those
                                    // moved to the line under the surface, where
                                    // they answer for the session as a whole.
                                    // The slim bar keeps attach and expand beside
                                    // the text; the full box seats expand in the
                                    // trailing corner and attach on the control
                                    // row below. Nothing is dropped from either
                                    // density.
                                    .map(|this| {
                                        if composer_is_slim {
                                            this.child(composer_instrument_hover_target(
                                                COMPOSER_ATTACH_HOVER_KEY,
                                                cx.entity_id(),
                                                Button::new("choose-composer-attachments")
                                                    .ghost()
                                                    .compact()
                                                    .size(px(COMPOSER_SLIM_ROW_CONTROL_SIZE))
                                                    .rounded(px(
                                                        COMPOSER_SLIM_ROW_CONTROL_SIZE / 2.0,
                                                    ))
                                                    .child(composer_instrument_glyph(
                                                        crate::animated_icon::AnimatedIcon::new(
                                                            crate::animated_icon::AnimatedIconKind::Paperclip,
                                                            attach_icon_t,
                                                        ),
                                                        COMPOSER_SURFACE_GLYPH_SIZE,
                                                        attach_ink,
                                                    ))
                                                    .tooltip(locale::text(
                                                        "Add attachments",
                                                        "添加附件",
                                                        "新增附件",
                                                    ))
                                                    .disabled(self.agent_action_pending)
                                                    .on_click(cx.listener({
                                                        let attach_session_id =
                                                            action_session_id.clone();
                                                        move |this, _, window, cx| {
                                                            this.choose_composer_attachments_for(
                                                                attach_session_id.clone(),
                                                                window,
                                                                cx,
                                                            )
                                                        }
                                                    })),
                                            ))
                                            .children(rephrase_control.take())
                                            .children(speech_control.take())
                                            .child(composer_instrument_hover_target(
                                                COMPOSER_EXPAND_HOVER_KEY,
                                                cx.entity_id(),
                                                Button::new("toggle-composer-expanded")
                                                    .ghost()
                                                    .compact()
                                                    .size(px(COMPOSER_SLIM_ROW_CONTROL_SIZE))
                                                    .rounded(px(
                                                        COMPOSER_SLIM_ROW_CONTROL_SIZE / 2.0,
                                                    ))
                                                    .child(composer_instrument_glyph(
                                                        crate::animated_icon::AnimatedIcon::new(
                                                            if self.composer_expanded {
                                                                crate::animated_icon::AnimatedIconKind::Minimize
                                                            } else {
                                                                crate::animated_icon::AnimatedIconKind::Maximize
                                                            },
                                                            expand_icon_t,
                                                        ),
                                                        COMPOSER_SURFACE_GLYPH_SIZE,
                                                        expand_ink,
                                                    ))
                                                    .tooltip(if self.composer_expanded {
                                                        locale::text(
                                                            "Collapse input",
                                                            "收起输入框",
                                                            "收合輸入框",
                                                        )
                                                    } else {
                                                        locale::text(
                                                            "Expand input",
                                                            "展开输入框",
                                                            "展開輸入框",
                                                        )
                                                    })
                                                    .on_click(cx.listener({
                                                        let expand_session_id =
                                                            action_session_id.clone();
                                                        move |this, _, _, cx| {
                                                            this.with_session_view_for_render(
                                                                expand_session_id.as_ref(),
                                                                |this| {
                                                                    this.composer_expanded =
                                                                        !this.composer_expanded;
                                                                },
                                                            );
                                                            this.notify_composer_view(
                                                                expand_session_id.as_ref(),
                                                                cx,
                                                            );
                                                            cx.notify();
                                                        }
                                                    })),
                                            ))
                                            .children(runtime_controls_cascade.take())
                                            .children(primary_action.take())
                                        } else {
                                            // One button in the corner: the clock
                                            // and the terminal live on the line
                                            // under the box now. It draws its own
                                            // glyph for the pointer's ink, so the
                                            // seat clears the kit's inset padding
                                            // (see the footer's instruments), and
                                            // it draws the slim row's 15px mark so
                                            // the same control reads the same size
                                            // in both densities.
                                            this.child(composer_instrument_hover_target(
                                                COMPOSER_EXPAND_HOVER_KEY,
                                                cx.entity_id(),
                                                Button::new("toggle-composer-expanded")
                                                    .xsmall()
                                                    .ghost()
                                                    .compact()
                                                    .size(px(COMPOSER_TRAILING_CONTROL_SIZE))
                                                    .p(px(0.0))
                                                    .child(composer_instrument_glyph(
                                                        crate::animated_icon::AnimatedIcon::new(
                                                            if self.composer_expanded {
                                                                crate::animated_icon::AnimatedIconKind::Minimize
                                                            } else {
                                                                crate::animated_icon::AnimatedIconKind::Maximize
                                                            },
                                                            expand_icon_t,
                                                        ),
                                                        COMPOSER_SURFACE_GLYPH_SIZE,
                                                        expand_ink,
                                                    ))
                                                    .tooltip(if self.composer_expanded {
                                                        locale::text(
                                                            "Collapse input",
                                                            "收起输入框",
                                                            "收合輸入框",
                                                        )
                                                    } else {
                                                        locale::text(
                                                            "Expand input",
                                                            "展开输入框",
                                                            "展開輸入框",
                                                        )
                                                    })
                                                    .on_click(cx.listener({
                                                        let expand_session_id =
                                                            action_session_id.clone();
                                                        move |this, _, _, cx| {
                                                            this.with_session_view_for_render(
                                                                expand_session_id.as_ref(),
                                                                |this| {
                                                                    this.composer_expanded =
                                                                        !this.composer_expanded;
                                                                },
                                                            );
                                                            this.notify_composer_view(
                                                                expand_session_id.as_ref(),
                                                                cx,
                                                            );
                                                            cx.notify();
                                                        }
                                                    })),
                                            ))
                                        }
                                    }),
                            )
                            .when_some(self.composer_message_schedule(), |this, schedule| {
                                this.child(self.render_message_schedule_draft_hint(schedule, cx))
                            })
                            // The full box keeps its control row under the
                            // text: attachments on the left, the run-configuration
                            // cascade and the send action on the right. The
                            // slim bar has already seated every one of these
                            // on its single row above. The usage ring and the
                            // schedule/terminal controls live on the footer
                            // line below, so neither density repeats them here.
                            .when(!composer_is_slim, |this| {
                                this.child(
                                h_flex()
                                    .w_full()
                                    .min_w_0()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .px_3()
                                    .pb_3()
                                    .child(
                                        h_flex()
                                            .id("composer-runtime-controls-left")
                                            .min_w_0()
                                            .flex_1()
                                            .items_center()
                                            .gap_1()
                                            .overflow_x_scroll()
                                            .child(composer_instrument_hover_target(
                                                COMPOSER_ATTACH_HOVER_KEY,
                                                cx.entity_id(),
                                                Button::new("choose-composer-attachments")
                                                    .ghost()
                                                    .compact()
                                                    .size(px(primary_action_size))
                                                    .rounded(px(primary_action_size / 2.0))
                                                    .child(composer_instrument_glyph(
                                                        crate::animated_icon::AnimatedIcon::new(
                                                            crate::animated_icon::AnimatedIconKind::Paperclip,
                                                            attach_icon_t,
                                                        ),
                                                        COMPOSER_SURFACE_GLYPH_SIZE,
                                                        attach_ink,
                                                    ))
                                                    .tooltip(locale::text(
                                                        "Add attachments",
                                                        "添加附件",
                                                        "新增附件",
                                                    ))
                                                    .disabled(self.agent_action_pending)
                                                    .on_click(cx.listener({
                                                        let attach_session_id =
                                                            action_session_id.clone();
                                                        move |this, _, window, cx| {
                                                            this.choose_composer_attachments_for(
                                                                attach_session_id.clone(),
                                                                window,
                                                                cx,
                                                            )
                                                        }
                                                    })),
                                            ))
                                            .children(rephrase_control.take())
                                            .children(speech_control.take())
                                            .children(runtime_controls_other)
                                    )
                                    .child(
                                        h_flex()
                                            .id("composer-runtime-controls-right")
                                            .flex_none()
                                            .items_center()
                                            .gap_1()
                                            .when_some(
                                                delegation_subject.as_ref().and_then(|mention| {
                                                    mention.agent_id.as_ref().map(|agent_id| {
                                                        mention
                                                            .label
                                                            .clone()
                                                            .unwrap_or_else(|| agent_id.to_string())
                                                    })
                                                }),
                                                |row, agent_label| {
                                                    // The same controls, pointed at somebody
                                                    // else's work: say so, or the reader
                                                    // cannot tell which session they are
                                                    // tuning.
                                                    row.child(
                                                        Tag::color(ColorName::Blue)
                                                            .xsmall()
                                                            .rounded_full()
                                                            .h(px(20.0))
                                                            .px_2()
                                                            .font_medium()
                                                            .child(locale::text(
                                                                "Delegating to",
                                                                "委派给",
                                                                "委派給",
                                                            ))
                                                            .child(format!(" {agent_label}")),
                                                    )
                                                },
                                            )
                                            .children(runtime_controls_cascade.take()),
                                    )
                                    .child(
                                        h_flex()
                                            .flex_none()
                                            .items_center()
                                            .gap_1()
                                            .children(primary_action.take()),
                                    ),
                                )
                            }),
                            )
                            .when_some(
                                crate::plugin_theme_visuals::render_composer_border_shimmer(
                                    "session",
                                    is_dark,
                                    pane_focused || composer_input_focused,
                                    self.plugin_reduced_motion(),
                                    composer_surface_radius,
                                    window,
                                    cx,
                                ),
                                |this, shimmer| this.child(shimmer),
                            )
                            .children(crate::plugin_theme_visuals::render_composer_decorations(
                                is_dark,
                            )),
                    )
                    .child(self.render_composer_footer(
                        enabled,
                        if composer_is_slim {
                            COMPOSER_SLIM_HORIZONTAL_PADDING
                        } else {
                            12.0
                        },
                        cx,
                    ))
            })
            .into_any_element()
    }

    fn render_composer_runtime_controls(
        &mut self,
        runtime_projection: Option<(
            SessionRuntimeSelection,
            Arc<SessionRuntimeOptionCatalog>,
            Rc<RuntimeCascadeProjection>,
        )>,
        session_uninitialized: bool,
        compact_runtime_controls: bool,
        cx: &mut Context<Self>,
    ) -> (AnyElement, Vec<AnyElement>) {
        let (runtime_controls_cascade, runtime_controls_other) =
            if let Some((desired, catalog, projection)) = runtime_projection {
                // The reasoning levels, conversation modes and feature
                // toggles live in the cascade's own docked options column
                // (see `render_composer_runtime_options`): one panel owns the
                // whole run configuration, and the composer's bar carries one
                // run-configuration control instead of a row of chips.
                let cascade = self.render_composer_runtime_cascade(
                    desired.clone(),
                    catalog,
                    projection.clone(),
                    compact_runtime_controls,
                    cx,
                );
                (cascade, Vec::<AnyElement>::new())
            } else if session_uninitialized && !compact_runtime_controls {
                // Imported sessions have no runtime selection yet. Offer the
                // session's Agent for first activation instead of hiding the
                // controls entirely.
                let enable_label = locale::text(
                    "Enable this Agent to start using it",
                    "启用此 Agent 后即可开始使用",
                    "啟用此 Agent 後即可開始使用",
                );
                let cascade = Button::new("composer-runtime-initialize")
                    .xsmall()
                    .ghost()
                    .h(px(32.0))
                    .px_2()
                    .tooltip(enable_label)
                    .child(
                        h_flex()
                            .gap_1p5()
                            .child(
                                Icon::new(IconName::Info).size(px(14.0)).text_color(
                                    theme::semantic_color("warning", cx.theme().is_dark()),
                                ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().foreground.opacity(0.72))
                                    .child(enable_label),
                            ),
                    )
                    .on_click(cx.listener({
                        let init_session_id = self.view_session_id.clone();
                        move |this, _, _, cx| {
                            this.with_session_view_for_render(init_session_id.as_ref(), |this| {
                                if let Some(selection) = this.view_runtime_selection() {
                                    this.initialize_uninitialized_session_runtime(selection, cx);
                                }
                                if let Some(agent_id) = init_session_id
                                    .as_ref()
                                    .or(this.selected_session_id.as_ref())
                                    .and_then(|session_id| this.session_agent_id(session_id))
                                {
                                    this.open_agent_auth_management(agent_id, cx);
                                }
                            });
                            cx.notify();
                        }
                    }))
                    .into_any_element();
                (cascade, Vec::new())
            } else {
                (Empty.into_any_element(), Vec::new())
            };
        (runtime_controls_cascade, runtime_controls_other)
    }

    #[allow(clippy::too_many_arguments)]
    fn render_composer_primary_action(
        &self,
        action_session_id: Option<VibexSessionId>,
        primary_action_size: f32,
        session_running: bool,
        can_send: bool,
        enabled: bool,
        live_turn_pending: bool,
        composer_background: Hsla,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if session_running {
            let stop_session_id = action_session_id.clone();
            Button::new("interrupt-agent")
                .danger()
                .compact()
                .size(px(primary_action_size))
                .rounded(px(primary_action_size / 2.0))
                .child(
                    div()
                        .size(px(10.0))
                        .rounded(px(2.0))
                        .bg(cx.theme().button_danger_foreground),
                )
                .tooltip(locale::text(
                    "Stop current response",
                    "停止当前回复",
                    "停止目前回覆",
                ))
                .disabled(self.agent_action_pending || !enabled)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.with_session_view_for_render(stop_session_id.as_ref(), |this| {
                        this.interrupt_session(window, cx)
                    })
                }))
                .into_any_element()
        } else {
            // The send disc is the one saturated control on the surface, and
            // the kit's disabled wash paints it at a tenth of the accent, which
            // on a dark page leaves a flat grey hole where the reader expects
            // the button. So the disc keeps its own fill — quiet until there is
            // something to send, bright once there is — while the button stays
            // disabled exactly as before: the press is what is gated, not the
            // picture.
            let send_ready = can_send && enabled && !self.agent_action_pending;
            let send_fill = if send_ready {
                cx.theme().foreground
            } else {
                motion::mix(cx.theme().foreground, composer_background, 0.62)
            };
            let send_ink = if send_ready {
                cx.theme().background
            } else {
                cx.theme().foreground.opacity(0.5)
            };
            let send_loading = self.agent_action_pending || live_turn_pending;
            Button::new("send-agent-message")
                // The variant owns the hover and active washes as well as the
                // rest fill: a direct `.hover(...)` on a Button collides with
                // the kit's own hover slot and panics.
                .custom(
                    ButtonCustomVariant::new(cx)
                        .color(send_fill)
                        .foreground(send_ink)
                        .hover(motion::mix(send_fill, cx.theme().background, 0.12))
                        .active(motion::mix(send_fill, cx.theme().background, 0.2)),
                )
                .compact()
                .size(px(primary_action_size))
                .rounded(px(primary_action_size / 2.0))
                .bg(send_fill)
                // The arrow is a child at a fixed size rather than the button's
                // icon: the kit draws an icon at three quarters of its button,
                // and a 24px arrow inside a 32px disc filled the circle edge to
                // edge instead of sitting in it. A pending send drops the arrow
                // and lets the button mount its own spinner in that place, so
                // the disc never shows two marks at once.
                .when(!send_loading, |button| {
                    button.child(
                        crate::plugin_theme_visuals::themed_icon(
                            "composer_send",
                            cx.theme().is_dark(),
                            || Icon::new(IconName::ArrowUp),
                        )
                        .size(px(16.0))
                        .text_color(send_ink),
                    )
                })
                .tooltip(if self.composer_message_schedule().is_some() {
                    locale::text("Schedule message", "定时发送", "定時傳送")
                } else {
                    locale::text("Send message", "发送消息", "傳送訊息")
                })
                .loading(send_loading)
                .disabled(!can_send || !enabled)
                .on_click(cx.listener({
                    let send_session_id = action_session_id.clone();
                    move |this, _, window, cx| {
                        this.with_session_view_for_render(send_session_id.as_ref(), |this| {
                            this.submit_composer(window, cx)
                        })
                    }
                }))
                .into_any_element()
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_composer_continuation_bar(
        &self,
        content_max_width: Option<f32>,
        auto_continue_toggle_session_id: Option<VibexSessionId>,
        auto_continue_enabled: bool,
        auto_continue_remaining: Option<u8>,
        continue_button_label: String,
        live_turn_pending: bool,
        action_session_id: Option<VibexSessionId>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        h_flex()
                        .w_full()
                        .flex_wrap()
                        .when_some(content_max_width, |this, max_width| {
                            this.max_w(px(max_width))
                        })
                        .min_h(px(42.0))
                        .items_center()
                        .gap_2()
                        .rounded_lg()
                        .border_1()
                        .border_color(cx.theme().danger.opacity(0.45))
                        .bg(cx.theme().danger.opacity(0.06))
                        .px_3()
                        .py_2()
                        .child(
                            Icon::new(IconName::TriangleAlert)
                                .small()
                                .text_color(cx.theme().danger),
                        )
                        .child(
                            div()
                                .min_w(px(180.0))
                                .flex_1()
                                .text_xs()
                                .child(locale::text(
                                    "The previous Agent turn did not finish normally. Continue in this session.",
                                    "上一次 Agent 执行未正常结束，请在此会话中继续。",
                                    "上一次 Agent 執行未正常結束，請在此會話中繼續。",
                                )),
                        )
                        .when_some(auto_continue_toggle_session_id, |this, session_id| {
                            let toggle_session_id = session_id.clone();
                            this.child(
                                h_flex()
                                    .flex_none()
                                    .gap_2()
                                    .child(
                                        Switch::new("auto-continue-agent")
                                            .small()
                                            .checked(auto_continue_enabled)
                                            .label(locale::text(
                                                "Auto continue",
                                                "自动继续",
                                                "自動繼續",
                                            ))
                                            .tooltip(locale::text(
                                                "Automatically continue unfinished turns",
                                                "自动继续未正常结束的回合",
                                                "自動繼續未正常結束的回合",
                                            ))
                                            .on_click(cx.listener(move |this, enabled, _, cx| {
                                                this.set_auto_continue_enabled(
                                                    toggle_session_id.clone(),
                                                    *enabled,
                                                    cx,
                                                )
                                            })),
                                    )
                                    .child(
                                        Button::new("continue-agent")
                                            .small()
                                            .primary()
                                            .when(auto_continue_remaining.is_some(), |button| {
                                                button.icon(IconName::Pause)
                                            })
                                            .label(continue_button_label)
                                            .tooltip(if auto_continue_remaining.is_some() {
                                                locale::text(
                                                    "Pause this automatic continuation",
                                                    "暂停本次自动继续",
                                                    "暫停本次自動繼續",
                                                )
                                            } else {
                                                locale::text(
                                                    "Continue this session",
                                                    "继续此会话",
                                                    "繼續此會話",
                                                )
                                            })
                                            .disabled(
                                                auto_continue_remaining.is_none()
                                                    && (self.agent_action_pending
                                                        || live_turn_pending),
                                            )
                                            .on_click(cx.listener({
                                                let continue_session_id = action_session_id.clone();
                                                move |this, _, _, cx| {
                                                    this.with_session_view_for_render(
                                                        continue_session_id.as_ref(),
                                                        |this| this.activate_continue_button(cx),
                                                    )
                                                }
                                            })),
                                    ),
                            )
                        })
                        .into_any_element()
    }
}
