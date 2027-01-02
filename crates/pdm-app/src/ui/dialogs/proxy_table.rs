use crate::app::{PdmApp, ProxyFormState, ProxyTestStatus, SettingsDialogState};
use crate::ui::theme;
use cpui::{Style, Ui};
use pdm_core::types::{ProxyConfig, ProxyProtocol};

const COL_NAME_W: f32 = 100.0;
const COL_TYPE_W: f32 = 62.0;
const COL_USER_W: f32 = 68.0;
const COL_ACTIONS_W: f32 = 148.0;

struct HostPortDisplay<'a>(&'a str, u16);

impl std::fmt::Display for HostPortDisplay<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.0.contains(':') && !self.0.starts_with('[') {
            write!(f, "[{}]:{}", self.0, self.1)
        } else {
            write!(f, "{}:{}", self.0, self.1)
        }
    }
}

pub fn render(app: &mut PdmApp, st: &mut SettingsDialogState, ui: &mut Ui<'_>) {
    let s = app.s();
    let mut proxy_to_edit: Option<String> = None;
    let mut proxy_to_test: Option<String> = None;
    let mut proxy_to_remove: Option<String> = None;
    let mut save_proxy_form = false;

    let mut proxy_names: Vec<String> = st.draft.proxies.keys().cloned().collect();
    proxy_names.sort_unstable();

    ui.container(
        Style::column()
            .w_fill()
            .rounded(8)
            .bg(theme::BG)
            .border(1, theme::BORDER),
    )
    .children(|ui| {
        // Table Header
        ui.container(
            Style::row()
                .w_fill()
                .h(28)
                .items_center()
                .px(10)
                .rounded_t(7)
                .bg(theme::MUTED_BG)
                .border_b(1, theme::BORDER),
        )
        .children(|ui| {
            ui.container(Style::row().w(COL_NAME_W).pr(6))
                .children(|ui| {
                    ui.text(s.settings.name)
                        .text_size(11)
                        .font_semibold()
                        .muted()
                        .truncate()
                        .w_fill();
                });
            ui.container(Style::row().w(COL_TYPE_W).pr(6))
                .children(|ui| {
                    ui.text(s.settings.r#type)
                        .text_size(11)
                        .font_semibold()
                        .muted()
                        .truncate()
                        .w_fill();
                });
            ui.container(Style::row().w_fill().pr(6)).children(|ui| {
                ui.text(s.settings.host_port)
                    .text_size(11)
                    .font_semibold()
                    .muted()
                    .truncate()
                    .w_fill();
            });
            ui.container(Style::row().w(COL_USER_W).pr(6))
                .children(|ui| {
                    ui.text(s.settings.username)
                        .text_size(11)
                        .font_semibold()
                        .muted()
                        .truncate()
                        .w_fill();
                });
            ui.container(Style::row().w(COL_ACTIONS_W));
        });

        // Rows
        if proxy_names.is_empty() {
            ui.container(Style::row().w_fill().justify_center().p(12))
                .children(|ui| {
                    ui.text(s.settings.no_proxy).muted();
                });
        } else {
            for (idx, name) in proxy_names.iter().enumerate() {
                let Some(proxy) = st.draft.proxies.get(name) else {
                    continue;
                };
                let proto = match proxy.protocol {
                    ProxyProtocol::Http => "HTTP",
                    ProxyProtocol::Https => "HTTPS",
                    ProxyProtocol::Socks5 => "SOCKS5",
                };
                let host_port = HostPortDisplay(&proxy.host, proxy.port);
                let user_mask = if proxy.username.is_empty() {
                    "—"
                } else {
                    "••••"
                };
                let test_status = st.test_results.get(name).cloned();

                ui.key(name.as_str(), |ui| {
                    let mut row_style = Style::column().w_fill().px(10).py(6).gap(4);
                    if idx > 0 {
                        row_style = row_style.border_t(1, theme::BORDER);
                    }
                    ui.container(row_style).children(|ui| {
                        ui.container(Style::row().w_fill().h(28).items_center())
                            .children(|ui| {
                                ui.container(Style::row().w(COL_NAME_W).pr(6))
                                    .children(|ui| {
                                        let resp = ui
                                            .text(name)
                                            .font_medium()
                                            .truncate()
                                            .w_fill()
                                            .response();
                                        ui.tooltip(&resp, name);
                                    });
                                ui.container(Style::row().w(COL_TYPE_W).pr(6))
                                    .children(|ui| {
                                        ui.text(proto).muted().truncate().w_fill();
                                    });
                                ui.container(Style::row().w_fill().pr(6)).children(|ui| {
                                    let resp = ui
                                        .text(&host_port)
                                        .mono()
                                        .text_size(12)
                                        .truncate()
                                        .w_fill()
                                        .response();
                                    ui.tooltip(&resp, &host_port);
                                });
                                ui.container(Style::row().w(COL_USER_W).pr(6))
                                    .children(|ui| {
                                        ui.text(user_mask).muted();
                                    });
                                ui.container(
                                    Style::row()
                                        .w(COL_ACTIONS_W)
                                        .items_center()
                                        .justify_end()
                                        .gap(4),
                                )
                                .children(|ui| {
                                    if ui.button(s.settings.edit).outline().small().clicked() {
                                        proxy_to_edit = Some(name.clone());
                                    }
                                    let testing =
                                        matches!(test_status, Some(ProxyTestStatus::Testing));
                                    let test_lbl = if testing { "…" } else { s.settings.test };
                                    if ui
                                        .button(test_lbl)
                                        .outline()
                                        .small()
                                        .disabled(testing)
                                        .clicked()
                                    {
                                        proxy_to_test = Some(name.clone());
                                    }
                                    if ui.button(s.settings.remove).outline().small().clicked() {
                                        proxy_to_remove = Some(name.clone());
                                    }
                                });
                            });

                        if let Some(ProxyTestStatus::Done {
                            ok,
                            latency_ms,
                            error,
                        }) = test_status
                        {
                            ui.container(Style::row().w_fill().items_center().gap(5))
                                .children(|ui| {
                                    let dot = if ok { theme::SUCCESS } else { theme::DANGER };
                                    ui.container(Style::row().w(6).h(6).rounded(3).bg(dot));
                                    if ok {
                                        ui.text(format_args!("{latency_ms} ms"))
                                            .text_size(11)
                                            .tabular_nums(true)
                                            .text_color(theme::SUCCESS);
                                    } else {
                                        let err_txt = error.as_deref().unwrap_or("FAIL");
                                        let resp = ui
                                            .text(err_txt)
                                            .text_size(11)
                                            .text_color(theme::DANGER)
                                            .truncate()
                                            .w_fill()
                                            .response();
                                        ui.tooltip(&resp, err_txt);
                                    }
                                });
                        }
                    });
                });
            }
        }

        // Inline Add / Edit Proxy Form
        if st.show_proxy_form {
            ui.container(
                Style::column()
                    .w_fill()
                    .gap(8)
                    .p(10)
                    .rounded_b(7)
                    .bg(theme::MUTED_BG)
                    .border_t(1, theme::BORDER),
            )
            .children(|ui| {
                ui.container(Style::row().w_fill().gap(8)).children(|ui| {
                    ui.container(Style::column().w_fill().gap(4))
                        .children(|ui| {
                            ui.text(s.settings.name).text_size(11).muted();
                            if ui
                                .text_input(&mut st.proxy_form.name)
                                .small()
                                .w_fill()
                                .changed()
                            {
                                st.proxy_form.error = None;
                            }
                        });
                    ui.container(Style::column().w_fill().gap(4))
                        .children(|ui| {
                            ui.text(s.settings.r#type).text_size(11).muted();
                            let proto_opts = [
                                (ProxyProtocol::Socks5, "SOCKS5"),
                                (ProxyProtocol::Http, "HTTP"),
                                (ProxyProtocol::Https, "HTTPS"),
                            ];
                            ui.select(&mut st.proxy_form.protocol, &proto_opts)
                                .small()
                                .w_fill();
                        });
                });

                ui.container(Style::row().w_fill().gap(8)).children(|ui| {
                    ui.container(Style::column().w_fill().gap(4))
                        .children(|ui| {
                            ui.text(s.settings.host).text_size(11).muted();
                            if ui
                                .text_input(&mut st.proxy_form.host)
                                .small()
                                .w_fill()
                                .changed()
                            {
                                st.proxy_form.error = None;
                            }
                        });
                    ui.container(Style::column().w_fill().gap(4))
                        .children(|ui| {
                            ui.text(s.settings.port).text_size(11).muted();
                            if ui
                                .text_input(&mut st.proxy_form.port)
                                .small()
                                .w_fill()
                                .changed()
                            {
                                st.proxy_form.error = None;
                            }
                        });
                });

                ui.container(Style::row().w_fill().gap(8)).children(|ui| {
                    ui.container(Style::column().w_fill().gap(4))
                        .children(|ui| {
                            ui.text(s.settings.username).text_size(11).muted();
                            ui.text_input(&mut st.proxy_form.username).small().w_fill();
                        });
                    ui.container(Style::column().w_fill().gap(4))
                        .children(|ui| {
                            ui.text(s.settings.password).text_size(11).muted();
                            ui.text_input(&mut st.proxy_form.password)
                                .small()
                                .password()
                                .w_fill();
                        });
                });

                if let Some(err) = &st.proxy_form.error {
                    ui.text(err).text_size(11.5).text_color(theme::DANGER);
                }

                ui.container(Style::row().w_fill().justify_end().gap(8))
                    .children(|ui| {
                        if ui.button(s.settings.cancel).outline().small().clicked() {
                            st.show_proxy_form = false;
                            st.editing_proxy = None;
                            st.proxy_form.error = None;
                        }
                        let save_lbl = if st.editing_proxy.is_some() {
                            s.settings.update_proxy
                        } else {
                            s.settings.add_proxy
                        };
                        if ui.button(save_lbl).primary().small().clicked() {
                            save_proxy_form = true;
                        }
                    });
            });
        } else {
            ui.container(Style::row().w_fill().p(8).border_t(1, theme::BORDER))
                .children(|ui| {
                    if ui.button(s.settings.add_proxy).outline().small().clicked() {
                        st.editing_proxy = None;
                        st.proxy_form = ProxyFormState::default();
                        st.show_proxy_form = true;
                    }
                });
        }
    });

    if let Some(name) = proxy_to_edit {
        if let Some(p) = st.draft.proxies.get(&name) {
            st.editing_proxy = Some(name.clone());
            st.proxy_form = ProxyFormState {
                name,
                protocol: p.protocol.clone(),
                host: p.host.clone(),
                port: p.port.to_string(),
                username: p.username.clone(),
                password: p.password.clone(),
                error: None,
            };
            st.show_proxy_form = true;
        }
    }

    if let Some(name) = proxy_to_test {
        // Test the draft proxy config directly if saved, or current saved config
        st.test_results
            .insert(name.clone(), ProxyTestStatus::Testing);
        // Save draft proxies temporarily? Better: test directly against the draft's ProxyConfig!
        if let Some(proxy_cfg) = st.draft.proxies.get(&name).cloned() {
            let proxy_url = pdm_core::services::settings_service::proxy_url(&proxy_cfg);
            let accept_invalid_certs = st.draft.danger_accept_invalid_certs;
            let network = app.network_svc.clone();
            let sender = app.sender.clone();
            app.rt.spawn(async move {
                match network
                    .test_proxy_with_tls(Some(&proxy_url), Some(accept_invalid_certs))
                    .await
                {
                    Ok(val) => {
                        let ok = val.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
                        let latency_ms =
                            val.get("latency_ms").and_then(|v| v.as_u64()).unwrap_or(0);
                        let error = val.get("error").and_then(|v| v.as_str()).map(String::from);
                        sender.send(crate::bridge::UiMsg::ProxyTestResult {
                            name,
                            ok,
                            latency_ms,
                            error,
                        });
                    }
                    Err(e) => {
                        sender.send(crate::bridge::UiMsg::ProxyTestResult {
                            name,
                            ok: false,
                            latency_ms: 0,
                            error: Some(e.to_string()),
                        });
                    }
                }
            });
        } else {
            app.spawn_proxy_test(name);
        }
    }

    if let Some(name) = proxy_to_remove {
        st.draft.proxies.remove(&name);
        if st.draft.default_proxy == name {
            st.draft.default_proxy.clear();
        }
        st.test_results.remove(&name);
        if st.editing_proxy.as_deref() == Some(name.as_str()) {
            st.editing_proxy = None;
            st.show_proxy_form = false;
            st.proxy_form = ProxyFormState::default();
        }
    }

    if save_proxy_form {
        match validate_proxy_form(
            &st.proxy_form.name,
            &st.proxy_form.host,
            &st.proxy_form.port,
        ) {
            Ok((name, host, port)) => {
                let duplicate = st.editing_proxy.as_deref() != Some(name.as_str())
                    && st.draft.proxies.contains_key(&name);
                if duplicate {
                    st.proxy_form.error = Some(s.settings.proxy_name_exists.to_string());
                } else {
                    if let Some(old_name) = st.editing_proxy.take() {
                        st.test_results.remove(&old_name);
                        if old_name != name {
                            st.draft.proxies.remove(&old_name);
                            if st.draft.default_proxy == old_name {
                                st.draft.default_proxy = name.clone();
                            }
                        }
                    }
                    st.test_results.remove(&name);
                    st.draft.proxies.insert(
                        name,
                        ProxyConfig {
                            protocol: st.proxy_form.protocol.clone(),
                            host,
                            port,
                            username: st.proxy_form.username.clone(),
                            password: st.proxy_form.password.clone(),
                        },
                    );
                    st.show_proxy_form = false;
                    st.proxy_form = ProxyFormState::default();
                }
            }
            Err(ProxyFormError::EmptyName) => {
                st.proxy_form.error = Some(s.settings.proxy_name_required.to_string());
            }
            Err(ProxyFormError::EmptyHost) => {
                st.proxy_form.error = Some(s.settings.proxy_host_required.to_string());
            }
            Err(ProxyFormError::InvalidHost) => {
                st.proxy_form.error = Some(s.settings.proxy_host_invalid.to_string());
            }
            Err(ProxyFormError::InvalidPort) => {
                st.proxy_form.error = Some(s.settings.proxy_port_invalid.to_string());
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyFormError {
    EmptyName,
    EmptyHost,
    InvalidHost,
    InvalidPort,
}

pub fn validate_proxy_form(
    name: &str,
    host: &str,
    port: &str,
) -> Result<(String, String, u16), ProxyFormError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(ProxyFormError::EmptyName);
    }
    let host = host.trim();
    if host.is_empty() {
        return Err(ProxyFormError::EmptyHost);
    }
    if host.contains("://") || host.chars().any(char::is_whitespace) {
        return Err(ProxyFormError::InvalidHost);
    }
    let port = port
        .trim()
        .parse::<u16>()
        .ok()
        .filter(|&p| p > 0)
        .ok_or(ProxyFormError::InvalidPort)?;
    Ok((name.to_string(), host.to_string(), port))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_proxy_form_rejects_empty_fields_and_bad_ports() {
        assert_eq!(
            validate_proxy_form("  ", "127.0.0.1", "1080"),
            Err(ProxyFormError::EmptyName)
        );
        assert_eq!(
            validate_proxy_form("Tokyo", " ", "1080"),
            Err(ProxyFormError::EmptyHost)
        );
        assert_eq!(
            validate_proxy_form("Tokyo", "http://127.0.0.1", "1080"),
            Err(ProxyFormError::InvalidHost)
        );
        assert_eq!(
            validate_proxy_form("Tokyo", "bad host", "1080"),
            Err(ProxyFormError::InvalidHost)
        );
        assert_eq!(
            validate_proxy_form("Tokyo", "127.0.0.1", "0"),
            Err(ProxyFormError::InvalidPort)
        );
        assert_eq!(
            validate_proxy_form("Tokyo", "127.0.0.1", "70000"),
            Err(ProxyFormError::InvalidPort)
        );
        assert_eq!(
            validate_proxy_form("Tokyo", "127.0.0.1", "abc"),
            Err(ProxyFormError::InvalidPort)
        );
        assert_eq!(
            validate_proxy_form(" Tokyo ", " 127.0.0.1 ", " 1080 "),
            Ok(("Tokyo".into(), "127.0.0.1".into(), 1080))
        );
    }
}
