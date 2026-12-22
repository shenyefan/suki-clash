use super::{
    ProfilesPage,
    model::{Document, DocumentKind, Encryption, valid_remote_url},
};
use crate::ui;
use crate::ui::theme::{control, layout, space, text};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme, Icon, IndexPath, Sizable, h_flex,
        input::{Editor, EditorState, Input, InputState, MaskPattern},
        searchable_list::SearchableListItem,
        select::{Select, SelectState},
        switch::Switch,
        v_flex,
    },
    *,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum EditorMode {
    Content,
    Information,
    Import,
}
impl SearchableListItem for Encryption {
    type Value = Self;
    fn title(&self) -> SharedString {
        match self {
            Self::None => "不加密",
            Self::X25519 => "Age X25519",
            Self::Pq => "Age PQ",
        }
        .into()
    }
    fn value(&self) -> &Self {
        self
    }
}
pub(super) type EncryptionSelect = Entity<SelectState<Vec<Encryption>>>;
pub(super) fn encryption_select(
    value: Encryption,
    window: &mut Window,
    cx: &mut App,
) -> EncryptionSelect {
    let choices = vec![Encryption::None, Encryption::X25519, Encryption::Pq];
    let index = choices
        .iter()
        .position(|item| *item == value)
        .map(IndexPath::new);
    cx.new(|cx| SelectState::new(choices, index, window, cx))
}
pub(super) struct ImportInputs {
    pub(super) encryption: EncryptionSelect,
    pub(super) url: Entity<InputState>,
    pub(super) token: Entity<InputState>,
    pub(super) agent: Entity<InputState>,
    pub(super) age: Entity<InputState>,
}
#[derive(Clone)]
struct ScopeChoice {
    id: Option<u64>,
    name: String,
}
impl SearchableListItem for ScopeChoice {
    type Value = Option<u64>;
    fn title(&self) -> SharedString {
        self.name.clone().into()
    }
    fn value(&self) -> &Self::Value {
        &self.id
    }
}
pub(super) struct DocumentEditor {
    owner: WeakEntity<ProfilesPage>,
    document: Document,
    initial: Document,
    submitting: bool,
    _submission: Option<Subscription>,
    mode: EditorMode,
    scope: Entity<SelectState<Vec<ScopeChoice>>>,
    scopes: Vec<ScopeChoice>,
    name: Entity<InputState>,
    url: Entity<InputState>,
    token: Entity<InputState>,
    agent: Entity<InputState>,
    age: Entity<InputState>,
    interval: Entity<InputState>,
    timeout: Entity<InputState>,
    content: Entity<EditorState>,
    with_proxy: bool,
    self_proxy: bool,
    accept_invalid_certs: bool,
    cleared_token: Option<String>,
    encryption: EncryptionSelect,
    _encryption_change: Subscription,
}
impl DocumentEditor {
    pub(super) fn new(
        owner: WeakEntity<ProfilesPage>,
        document: Document,
        mode: EditorMode,
        import_inputs: Option<ImportInputs>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut scopes = vec![ScopeChoice {
            id: None,
            name: "所有订阅（全局）".to_owned(),
        }];
        scopes.extend(
            super::store::load(false, cx)
                .map(|(docs, _)| docs)
                .unwrap_or_default()
                .into_iter()
                .map(|doc| ScopeChoice {
                    id: Some(doc.id),
                    name: doc.name,
                }),
        );
        if let Some(id) = document.scope_profile
            && !scopes.iter().any(|scope| scope.id == Some(id))
        {
            scopes.push(ScopeChoice {
                id: Some(id),
                name: document.scope_name.clone(),
            });
        }
        let index = scopes
            .iter()
            .position(|scope| scope.id == document.scope_profile)
            .unwrap_or(0);
        let scope =
            cx.new(|cx| SelectState::new(scopes.clone(), Some(IndexPath::new(index)), window, cx));
        let importing = mode == EditorMode::Import;

        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(if importing {
                    String::new()
                } else {
                    document.name.clone()
                })
                .placeholder(if importing {
                    "自动获取"
                } else {
                    "配置名称"
                })
        });
        let url = import_inputs
            .as_ref()
            .map(|inputs| inputs.url.clone())
            .unwrap_or_else(|| {
                cx.new(|cx| {
                    InputState::new(window, cx)
                        .default_value(document.url.clone())
                        .placeholder("https://example.com/config.yaml")
                })
            });
        let token = import_inputs
            .as_ref()
            .map(|inputs| inputs.token.clone())
            .unwrap_or_else(|| {
                cx.new(|cx| {
                    InputState::new(window, cx)
                        .default_value(document.token.clone())
                        .placeholder("留空保留已保存凭据")
                        .masked(true)
                })
            });
        let agent = import_inputs
            .as_ref()
            .map(|inputs| inputs.agent.clone())
            .unwrap_or_else(|| {
                cx.new(|cx| {
                    InputState::new(window, cx)
                        .default_value(document.user_agent.clone())
                        .placeholder("留空使用全局默认")
                })
            });
        let encryption = import_inputs
            .as_ref()
            .map(|inputs| inputs.encryption.clone())
            .unwrap_or_else(|| encryption_select(document.encryption, window, cx));
        let encryption_change = cx.subscribe(
            &encryption,
            |_, _, _: &gpui_kit::component::select::SelectEvent<Vec<Encryption>>, cx| cx.notify(),
        );
        let age = import_inputs
            .as_ref()
            .map(|inputs| inputs.age.clone())
            .unwrap_or_else(|| {
                cx.new(|cx| {
                    InputState::new(window, cx)
                        .default_value(document.age_key.clone())
                        .placeholder("留空保留已保存凭据")
                        .masked(true)
                })
            });
        let interval = cx.new(|cx| {
            InputState::new(window, cx)
                .mask_pattern(MaskPattern::number(None))
                .default_value(document.interval.clone())
                .placeholder("自动获取")
        });
        let timeout = cx.new(|cx| {
            InputState::new(window, cx)
                .mask_pattern(MaskPattern::number(None))
                .default_value(document.timeout.clone())
        });
        let content = cx.new(|cx| {
            ui::editor::state(
                if document.kind == DocumentKind::JavaScript {
                    "javascript"
                } else {
                    "yaml"
                },
                document.content.clone(),
                true,
                window,
                cx,
            )
        });
        let submission = owner.upgrade().map(|owner| {
            cx.observe_in(&owner, window, |this, owner, window, cx| {
                if this.submitting && !owner.read(cx).saving {
                    this.submitting = false;
                    if owner.read(cx).rejected {
                        this.restore_choices(window, cx);
                    } else if let Some(document) = owner
                        .read(cx)
                        .documents
                        .iter()
                        .find(|document| document.id == this.document.id)
                    {
                        this.initial = document.clone();
                    }
                }
            })
        });
        Self {
            initial: document.clone(),
            submitting: false,
            _submission: submission,
            with_proxy: document.with_proxy && !document.self_proxy,
            self_proxy: document.self_proxy,
            accept_invalid_certs: document.accept_invalid_certs,
            cleared_token: None,
            encryption,
            _encryption_change: encryption_change,
            owner,
            document,
            mode,
            scope,
            scopes,
            name,
            url,
            token,
            agent,
            age,
            interval,
            timeout,
            content,
        }
    }
    fn restore_choices(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.document.enabled = self.initial.enabled;
        self.with_proxy = self.initial.with_proxy && !self.initial.self_proxy;
        self.self_proxy = self.initial.self_proxy;
        self.accept_invalid_certs = self.initial.accept_invalid_certs;
        self.scope.update(cx, |state, cx| {
            state.set_selected_value(&self.initial.scope_profile, window, cx)
        });
        cx.notify();
    }

    pub(super) fn revision(&self, cx: &App) -> Vec<String> {
        vec![
            self.document.enabled.to_string(),
            self.cleared_token.is_some().to_string(),
            format!("{:?}", self.encryption.read(cx).selected_value()),
            self.with_proxy.to_string(),
            self.self_proxy.to_string(),
            self.accept_invalid_certs.to_string(),
            self.name.read(cx).value().to_string(),
            self.url.read(cx).value().to_string(),
            self.token.read(cx).value().to_string(),
            self.agent.read(cx).value().to_string(),
            self.age.read(cx).value().to_string(),
            self.interval.read(cx).value().to_string(),
            self.timeout.read(cx).value().to_string(),
            self.content.read(cx).value().to_string(),
            self.scope
                .read(cx)
                .selected_value()
                .map(|id| {
                    id.map(|id| id.to_string())
                        .unwrap_or_else(|| "global".into())
                })
                .unwrap_or_default(),
        ]
    }
    pub(super) fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self
            .owner
            .upgrade()
            .is_some_and(|owner| owner.read(cx).saving)
        {
            return false;
        }
        let mut document = self.document.clone();
        document.with_proxy = self.with_proxy;
        document.self_proxy = self.self_proxy;
        document.accept_invalid_certs = self.accept_invalid_certs;
        document.credentials = super::credentials::CredentialEdits::from_inputs(
            self.token.read(cx).value().as_ref(),
            self.age.read(cx).value().as_ref(),
        );
        if self.token.read(cx).value().is_empty() && self.cleared_token.is_some() {
            document.credentials.token = super::credentials::SecretEdit::Clear;
        }
        if self.mode == EditorMode::Content {
            document.content = self.content.read(cx).value().to_string();
        } else {
            if let Some(id) = self.scope.read(cx).selected_value()
                && let Some(scope) = self.scopes.iter().find(|scope| &scope.id == id)
            {
                document.scope_profile = scope.id;
                document.scope_name = scope.name.clone();
            }
            document.name = self.name.read(cx).value().to_string().trim().to_owned();
            document.url = self.url.read(cx).value().to_string().trim().to_owned();
            if document.name.is_empty() && self.mode != EditorMode::Import {
                ui::show_error("填写配置名称".into(), window, cx);
                cx.notify();
                self.restore_choices(window, cx);
                return false;
            }
            if (self.mode == EditorMode::Import || !document.url.is_empty())
                && !valid_remote_url(&document.url)
            {
                ui::show_error(
                    "地址需以 http:// 或 https:// 开头，并包含有效主机名".into(),
                    window,
                    cx,
                );
                cx.notify();
                self.restore_choices(window, cx);
                return false;
            }
            document.interval = self.interval.read(cx).value().to_string();
            document.timeout = self.timeout.read(cx).value().to_string();
            if !(self.mode == EditorMode::Import && document.interval.is_empty())
                && document
                    .interval
                    .parse::<u32>()
                    .ok()
                    .filter(|value| *value <= 525600)
                    .is_none()
            {
                ui::show_error("更新间隔需为 0–525600 分钟".into(), window, cx);
                self.restore_choices(window, cx);
                return false;
            }
            if document.is_remote()
                && document
                    .timeout
                    .parse::<u32>()
                    .ok()
                    .filter(|n| *n > 0)
                    .is_none()
            {
                ui::show_error("下载超时需为大于 0 的整数".into(), window, cx);
                cx.notify();
                self.restore_choices(window, cx);
                return false;
            }
            document.token = self.token.read(cx).value().to_string();
            document.user_agent = self.agent.read(cx).value().to_string();
            document.encryption = self
                .encryption
                .read(cx)
                .selected_value()
                .copied()
                .unwrap_or_default();
            if document.encryption == Encryption::None {
                document.age_key.clear();
                document.credentials.age = if self.initial.encryption != Encryption::None {
                    super::credentials::SecretEdit::Clear
                } else {
                    super::credentials::SecretEdit::Keep
                };
            } else {
                document.age_key = self.age.read(cx).value().to_string();
            }
        }
        let editor = (cx.weak_entity(), self.revision(cx));
        match self.owner.update(cx, |owner, cx| {
            owner.save_document_with(document, Some(editor), window, cx)
        }) {
            Ok(Ok(())) => {
                self.submitting = true;
                false
            }
            Ok(Err(error)) => {
                self.restore_choices(window, cx);
                ui::show_error(error, window, cx);
                cx.notify();
                false
            }
            Err(_) => true,
        }
    }
}
impl Render for DocumentEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut content = v_flex().gap(space::LG);
        if self.mode == EditorMode::Content {
            return content
                .size_full()
                .min_h(space::NONE)
                .child(
                    h_flex()
                        .flex_shrink_0()
                        .gap(space::SM)
                        .text_color(cx.theme().muted_foreground)
                        .child(Icon::new(IconName::FileCode).size(layout::ICON))
                        .child(format!(
                            "{}.{}",
                            self.document.name,
                            self.document.kind.extension()
                        ))
                        .child(div().flex_1())
                        .child(
                            ui::icon_button("validate-document-yaml", IconName::Check, "检查语法")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    crate::core::request(
                                        crate::core::Command::CheckDocument {
                                            kind: this.document.kind,
                                            content: this.content.read(cx).value().to_string(),
                                        },
                                        window,
                                        cx,
                                    );
                                })),
                        )
                        .child(
                            ui::icon_button("copy-editor-file", IconName::Copy, "复制").on_click(
                                cx.listener(|this, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        this.content.read(cx).value().to_string(),
                                    ))
                                }),
                            ),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_h(space::NONE)
                        .font_family(text::FONT)
                        .child(
                            Editor::new(&self.content)
                                .w_full()
                                .h_full()
                                .aria_label("配置文件内容"),
                        ),
                );
        }
        let mut form = ui::form().child(ui::field_label(
            "名称",
            Input::new(&self.name)
                .id("document-name")
                .with_size(control::STANDARD)
                .w_full()
                .aria_label("名称"),
        ));
        let remote = self.mode == EditorMode::Import || self.document.is_remote();
        if remote {
            form = form
                .child(ui::field_label(
                    "订阅地址",
                    Input::new(&self.url)
                        .id("document-url")
                        .with_size(control::STANDARD)
                        .w_full()
                        .aria_label("订阅地址"),
                ))
                .child(ui::field_label(
                    "User-Agent",
                    Input::new(&self.agent)
                        .id("document-agent")
                        .with_size(control::STANDARD)
                        .w_full()
                        .aria_label("User-Agent"),
                ))
                .child(
                    ui::form_row()
                        .child(
                            ui::field_label(
                                "更新间隔（分钟）",
                                Input::new(&self.interval)
                                    .w_full()
                                    .with_size(control::STANDARD)
                                    .aria_label("更新间隔（分钟）"),
                            )
                            .flex_1(),
                        )
                        .child(
                            ui::field_label(
                                "超时（秒）",
                                Input::new(&self.timeout)
                                    .w_full()
                                    .with_size(control::STANDARD)
                                    .aria_label("下载超时（秒）"),
                            )
                            .flex_1(),
                        ),
                )
                .child(ui::field_label(
                    "访问令牌",
                    Input::new(&self.token)
                        .id("document-token")
                        .mask_toggle()
                        .with_size(control::STANDARD)
                        .w_full()
                        .aria_label("访问令牌")
                        .when(self.mode == EditorMode::Information, |input| {
                            input.suffix(
                                ui::icon_button(
                                    "clear-saved-token",
                                    if self.cleared_token.is_some() {
                                        IconName::RotateCcw
                                    } else {
                                        IconName::Trash
                                    },
                                    if self.cleared_token.is_some() {
                                        "撤销清除令牌"
                                    } else {
                                        "清除已保存令牌"
                                    },
                                )
                                .on_click(cx.listener(
                                    |this, _, window, cx| {
                                        let value =
                                            if let Some(previous) = this.cleared_token.take() {
                                                previous
                                            } else {
                                                this.cleared_token =
                                                    Some(this.token.read(cx).value().to_string());
                                                String::new()
                                            };
                                        this.token.update(cx, |state, cx| {
                                            state.set_value(value, window, cx)
                                        });
                                        cx.notify();
                                    },
                                )),
                            )
                        }),
                ));

            if self.document.kind == DocumentKind::Profile {
                form = form.child(ui::field_label(
                    "加密方式",
                    Select::new(&self.encryption)
                        .with_size(control::STANDARD)
                        .w_full()
                        .accessibility_label("加密方式"),
                ));
                if self
                    .encryption
                    .read(cx)
                    .selected_value()
                    .is_some_and(|value| *value != Encryption::None)
                {
                    form = form.child(ui::field_label(
                        "Age 私钥",
                        Input::new(&self.age)
                            .id("document-age")
                            .mask_toggle()
                            .with_size(control::STANDARD)
                            .w_full()
                            .aria_label("Age 私钥"),
                    ));
                }
            }
        }
        if self.document.kind != DocumentKind::Profile {
            form = form
                .child(ui::field_label(
                    "作用范围",
                    Select::new(&self.scope)
                        .with_size(control::STANDARD)
                        .w_full()
                        .accessibility_label("覆写作用范围"),
                ))
                .child(
                    ui::form_row()
                        .items_center()
                        .justify_between()
                        .child("启用此覆写")
                        .child(
                            Switch::new("editor-enabled")
                                .with_size(control::STANDARD)
                                .checked(self.document.enabled)
                                .accessibility_label("启用此覆写")
                                .on_change(cx.listener(|this, value, _, cx| {
                                    this.document.enabled = *value;
                                    cx.notify();
                                })),
                        ),
                );
        }
        if remote {
            for (key, label, checked) in [
                ("with-proxy", "使用系统代理", self.with_proxy),
                ("self-proxy", "使用内核代理", self.self_proxy),
                ("invalid-certs", "忽略证书错误", self.accept_invalid_certs),
            ] {
                form = form.child(
                    ui::form_row()
                        .items_center()
                        .justify_between()
                        .child(label)
                        .child(
                            Switch::new(key)
                                .with_size(control::STANDARD)
                                .checked(checked)
                                .accessibility_label(label)
                                .on_change(cx.listener(move |this, checked, _, cx| {
                                    match key {
                                        "with-proxy" => {
                                            this.with_proxy = *checked;
                                            if *checked {
                                                this.self_proxy = false;
                                            }
                                        }
                                        "self-proxy" => {
                                            this.self_proxy = *checked;
                                            if *checked {
                                                this.with_proxy = false;
                                            }
                                        }
                                        _ => this.accept_invalid_certs = *checked,
                                    }
                                    cx.notify();
                                })),
                        ),
                );
            }
        }
        content = content.flex_none().child(form);
        content
    }
}

#[cfg(test)]
mod tests {
    use super::ScopeChoice;
    use gpui_kit::component::{IndexPath, select::SelectState};
    use gpui_kit::{AppContext, TestAppContext};

    #[gpui_kit::test]
    fn scope_values_distinguish_duplicate_names_and_global_label(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let window = cx.add_empty_window();
        window.update(|window, cx| {
            let choices = vec![
                ScopeChoice {
                    id: None,
                    name: "所有订阅（全局）".into(),
                },
                ScopeChoice {
                    id: Some(1),
                    name: "同名".into(),
                },
                ScopeChoice {
                    id: Some(2),
                    name: "同名".into(),
                },
                ScopeChoice {
                    id: Some(3),
                    name: "所有订阅（全局）".into(),
                },
            ];
            let state =
                cx.new(|cx| SelectState::new(choices.clone(), Some(IndexPath::new(2)), window, cx));
            assert_eq!(state.read(cx).selected_value(), Some(&Some(2)));
            state.update(cx, |state, cx| {
                state.set_selected_index(Some(IndexPath::new(3)), window, cx)
            });
            assert_eq!(state.read(cx).selected_value(), Some(&Some(3)));
            state.update(cx, |state, cx| {
                state.set_selected_index(Some(IndexPath::new(0)), window, cx)
            });
            assert_eq!(state.read(cx).selected_value(), Some(&None));
        });
    }
}
