//! Settings overlay: model, appearance, speech, connected tools and privacy.
use crate::app::{choices, open_link, Choice, ChoiceSelect, MacBot};
use gpui_kit::component::{
    button::{Button, ButtonVariants},
    checkbox::Checkbox,
    h_flex,
    input::{Input, InputEvent, InputState, Textarea, TextareaState},
    select::{Select, SelectState},
    v_flex, ActiveTheme, Disableable, IconName, Sizable,
};
use gpui_kit::{prelude::FluentBuilder, *};
use reqwest::Method;
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

const REASONING: [(&str, &str); 3] = [("low", "Low"), ("medium", "Medium"), ("high", "High")];
const WHISPER: [(&str, &str); 2] = [("tiny", "Tiny · lighter"), ("small", "Small · more accurate")];
const LANGUAGE: [(&str, &str); 3] = [("es", "Spanish"), ("en", "English"), ("auto", "Detect automatically")];
const TRANSPORT: [(&str, &str); 2] = [("http", "Remote or local HTTP service"), ("stdio", "Local program or public npm package")];
const ERASE: &str = "ERASE MY WORKSPACE";

pub struct SettingsPanel {
    pub open: bool,
    pub theme: String,
    theme_file: PathBuf,
    reasoning: ChoiceSelect,
    whisper: ChoiceSelect,
    language: ChoiceSelect,
    transport: ChoiceSelect,
    name: Entity<InputState>,
    address: Entity<InputState>,
    arguments: Entity<InputState>,
    cwd: Entity<InputState>,
    credentials: Entity<InputState>,
    import: Entity<TextareaState>,
    erase: Entity<InputState>,
    servers: Vec<Value>,
    capabilities: Value,
    privacy: Value,
    trusted: bool,
    editing: Option<String>,
    status: String,
    /// A conversation delete or workspace erase is in flight.
    working: bool,
    /// A connection change is in flight or the rows on screen are not fresh yet.
    connections_busy: bool,
    saving: bool,
    /// The conversation the user asked to delete; the prompt hides if another one is opened.
    confirm_delete: Option<String>,
}

/// Turns a pasted MCP config (one server, or `{"mcpServers": {...}}`) into disabled, untrusted connections.
fn import_bodies(raw: &str) -> Result<Vec<Value>, String> {
    let invalid = || "Paste a JSON object with your MCP connection: a \"command\" or a \"url\" for each server.".to_string();
    let value: Value = serde_json::from_str(raw).map_err(|_| invalid())?;
    let servers: Vec<(Option<&String>, &Value)> = match value.get("mcpServers") {
        Some(Value::Object(servers)) if !servers.is_empty() => servers.iter().map(|(name, config)| (Some(name), config)).collect(),
        Some(_) => return Err(invalid()),
        None => vec![(None, &value)],
    };
    servers
        .into_iter()
        .map(|(name, config)| {
            let Value::Object(config) = config else { return Err(invalid()) };
            // An empty "url" is how the API returns local connections, so it means stdio.
            let filled = |key: &str| config.get(key).and_then(Value::as_str).is_some_and(|text| !text.trim().is_empty());
            let http = filled("url");
            if !http && !filled("command") {
                return Err(invalid());
            }
            let mut config = config.clone();
            config.insert("transport".into(), json!(if http { "http" } else { "stdio" }));
            config.insert("enabled".into(), json!(false));
            config.insert("trusted".into(), json!(false));
            if let Some(name) = name {
                config.insert("name".into(), json!(name));
            }
            Ok(Value::Object(config))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::import_bodies;

    #[test]
    fn imports_reject_servers_that_are_not_objects() {
        assert!(import_bodies(r#"{"mcpServers":{"broken":"server.exe"}}"#).is_err());
        assert!(import_bodies(r#"{"mcpServers":{}}"#).is_err());
        assert!(import_bodies(r#"{"name":"no address"}"#).is_err());
        assert!(import_bodies("[1]").is_err());
        let bodies = import_bodies(r#"{"mcpServers":{"Tools":{"command":"tools.exe"},"Web":{"url":"https://x.test/mcp"}}}"#).unwrap();
        assert_eq!(bodies.len(), 2);
        assert!(bodies.iter().all(|body| body["enabled"] == false && body["trusted"] == false));
        assert!(bodies.iter().any(|body| body["name"] == "Web" && body["transport"] == "http"));
        let local = import_bodies(r#"{"name":"Local","command":"tools.exe","url":""}"#).unwrap();
        assert_eq!(local[0]["transport"], "stdio");
    }
}

fn select(items: &[(&'static str, &str)], window: &mut Window, cx: &mut Context<MacBot>) -> ChoiceSelect {
    let items = choices(items);
    cx.new(|cx| SelectState::new(items, Some(Default::default()), window, cx))
}

fn pick(select: &ChoiceSelect, items: &[(&'static str, &str)], value: &str, window: &mut Window, cx: &mut Context<MacBot>) {
    if let Some((value, _)) = items.iter().find(|(item, _)| *item == value) {
        select.update(cx, |select, cx| select.set_selected_value(value, window, cx));
    }
}

fn selected(select: &ChoiceSelect, cx: &App) -> Option<&'static str> {
    select.read(cx).selected_value().copied()
}

fn text(input: &Entity<InputState>, cx: &App) -> String {
    input.read(cx).value().trim().to_string()
}

fn label(text: &'static str) -> Div {
    div().text_sm().font_weight(FontWeight::SEMIBOLD).child(text)
}

impl SettingsPanel {
    pub fn new(data: &Path, window: &mut Window, cx: &mut Context<MacBot>, subscriptions: &mut Vec<Subscription>) -> Self {
        let theme_file = data.join("theme.txt");
        let theme = std::fs::read_to_string(&theme_file).unwrap_or_default().trim().to_string();
        let input = |placeholder: &'static str, window: &mut Window, cx: &mut Context<MacBot>| {
            cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
        };
        let name = input("My creative tools", window, cx);
        let address = input("https://example.com/mcp", window, cx);
        let arguments = input(r#"["-y", "your-package@1.0.0"]"#, window, cx);
        let cwd = input("Optional", window, cx);
        let credentials = cx.new(|cx| InputState::new(window, cx).masked(true).placeholder("{}"));
        let erase = input(ERASE, window, cx);
        let import = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(3, 8)
                .placeholder(r#"{"mcpServers":{"My tools":{"command":"path/to/server.exe","args":[]}}}"#)
        });
        // Buttons enable as these fields fill in, so every edit redraws the panel.
        for field in [&name, &address, &erase] {
            subscriptions.push(cx.subscribe(field, |_, _, _: &InputEvent, cx| cx.notify()));
        }
        subscriptions.push(cx.subscribe(&import, |_, _, _: &InputEvent, cx| cx.notify()));
        let transport = select(&TRANSPORT, window, cx);
        subscriptions.push(cx.subscribe(&transport, |_, _, _: &gpui_kit::component::select::SelectEvent<Vec<Choice>>, cx| cx.notify()));
        Self {
            open: false,
            theme: if ["light", "dark"].contains(&theme.as_str()) { theme } else { "system".into() },
            theme_file,
            reasoning: select(&REASONING, window, cx),
            whisper: select(&WHISPER, window, cx),
            language: select(&LANGUAGE, window, cx),
            transport,
            name,
            address,
            arguments,
            cwd,
            credentials,
            import,
            erase,
            servers: Vec::new(),
            capabilities: Value::Null,
            privacy: Value::Null,
            trusted: false,
            editing: None,
            status: String::new(),
            working: false,
            connections_busy: false,
            saving: false,
            confirm_delete: None,
        }
    }
}

impl MacBot {
    pub(crate) fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let config = self.config.clone();
        let panel = &self.settings;
        pick(&panel.reasoning, &REASONING, config["reasoning"].as_str().unwrap_or("medium"), window, cx);
        // MacBot 0.5 saved "base"; the backend now serves it with the small model.
        let whisper = match config["whisper_model"].as_str() {
            Some("tiny") => "tiny",
            _ => "small",
        };
        pick(&panel.whisper, &WHISPER, whisper, window, cx);
        pick(&panel.language, &LANGUAGE, config["language"].as_str().unwrap_or("en"), window, cx);
        self.settings.open = true;
        self.settings.confirm_delete = None;
        // A connection change still running reloads the list when it ends; reloading now would unlock it early.
        if !self.settings.connections_busy {
            self.settings.connections_busy = true;
            self.load_connections(window, cx);
        }
        self.run(window, cx, |api| api.get("/privacy"), |this, result, _, _| {
            if let Some(privacy) = this.fail(result) {
                this.settings.privacy = privacy;
            }
        });
        cx.notify();
    }

    fn load_connections(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.run(window, cx, |api| Ok((api.get("/mcp/servers")?, api.get("/capabilities")?)), |this, result, _, _| {
            // Controls unlock only with fresh rows: an action on a stale row would resend its old trust setting.
            this.settings.connections_busy = false;
            match this.fail(result) {
                Some((servers, capabilities)) => {
                    this.settings.servers = servers.as_array().cloned().unwrap_or_default();
                    this.settings.capabilities = capabilities;
                }
                // Without fresh rows nothing stays clickable; reopening Settings loads them again.
                None => this.settings.servers.clear(),
            }
        });
    }

    /// Runs one connection change, then reloads the list.
    fn connection_action(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        work: impl FnOnce(crate::api::Api) -> Result<String, String> + Send + 'static,
    ) {
        self.settings.connections_busy = true;
        self.settings.status.clear();
        self.run(window, cx, work, |this, result, window, cx| {
            if let Some(status) = this.fail(result) {
                this.settings.status = status;
            }
            this.load_connections(window, cx);
        });
    }

    fn reset_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let panel = &mut self.settings;
        panel.editing = None;
        panel.trusted = false;
        for (field, value) in [(&panel.name, ""), (&panel.address, ""), (&panel.arguments, "[]"), (&panel.cwd, ""), (&panel.credentials, "{}")] {
            field.update(cx, |state, cx| state.set_value(value, window, cx));
        }
        pick(&panel.transport, &TRANSPORT, "http", window, cx);
    }

    fn edit_server(&mut self, server: &Value, window: &mut Window, cx: &mut Context<Self>) {
        let http = server["transport"] == "http";
        let panel = &mut self.settings;
        panel.editing = server["id"].as_str().map(String::from);
        panel.trusted = server["trusted"] == true;
        let fields = [
            (&panel.name, server["name"].as_str().unwrap_or_default().to_string()),
            (&panel.address, server[if http { "url" } else { "command" }].as_str().unwrap_or_default().to_string()),
            (&panel.arguments, server["args"].to_string()),
            (&panel.cwd, server["cwd"].as_str().unwrap_or_default().to_string()),
            (&panel.credentials, server[if http { "headers" } else { "env" }].to_string()),
        ];
        for (field, value) in fields {
            field.update(cx, |state, cx| state.set_value(value, window, cx));
        }
        pick(&panel.transport, &TRANSPORT, if http { "http" } else { "stdio" }, window, cx);
    }

    fn save_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let panel = &self.settings;
        let transport = selected(&panel.transport, cx).unwrap_or("http");
        let address = text(&panel.address, cx);
        let parsed = (|| -> Result<Value, String> {
            let raw = text(&panel.credentials, cx);
            let values: Map<String, Value> = if raw.is_empty() {
                Map::new()
            } else {
                serde_json::from_str(&raw)
                    .map_err(|_| "Credentials must be a JSON object, for example {\"API_KEY\": \"…\"}.".to_string())?
            };
            let args: Vec<String> = if transport == "stdio" {
                serde_json::from_str(&text(&panel.arguments, cx)).map_err(|_| "Arguments must be a JSON list of text values.".to_string())?
            } else {
                Vec::new()
            };
            let http = transport == "http";
            Ok(json!({
                "name": text(&panel.name, cx),
                "transport": transport,
                "command": if http { "" } else { address.as_str() },
                "url": if http { address.as_str() } else { "" },
                "args": args,
                "headers": if http { Value::Object(values.clone()) } else { json!({}) },
                "env": if http { json!({}) } else { Value::Object(values) },
                "enabled": false,
                "trusted": panel.trusted,
                "cwd": if http { String::new() } else { text(&panel.cwd, cx) },
            }))
        })();
        let body = match parsed {
            Ok(body) => body,
            Err(error) => {
                self.error = error;
                return cx.notify();
            }
        };
        let editing = panel.editing.clone();
        self.reset_form(window, cx);
        self.connection_action(window, cx, move |api| {
            match editing {
                Some(id) => api.json(Method::PUT, &format!("/mcp/servers/{id}"), Some(body))?,
                None => api.post("/mcp/servers", Some(body))?,
            };
            Ok("Connection saved. Inspect its tools, then enable it.".into())
        });
    }

    fn import_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let bodies = match import_bodies(&self.settings.import.read(cx).value()) {
            Ok(bodies) => bodies,
            Err(error) => {
                self.error = error;
                return cx.notify();
            }
        };
        self.settings.connections_busy = true;
        self.settings.status.clear();
        let work = move |api: crate::api::Api| {
            for (index, body) in bodies.iter().enumerate() {
                if let Err(error) = api.post("/mcp/servers", Some(body.clone())) {
                    if index == 0 {
                        return Err(error);
                    }
                    // The servers before this one are saved; only the rest stays in the box, so a retry adds no duplicates.
                    let rest: Map<String, Value> =
                        bodies[index..].iter().map(|body| (body["name"].as_str().unwrap_or_default().to_string(), body.clone())).collect();
                    let status = format!("{index} saved. The rest could not be saved: {error}");
                    return Ok((status, Some(json!({ "mcpServers": rest }).to_string())));
                }
            }
            Ok(("Connection saved. Inspect its tools, then enable it when you are ready.".to_string(), None))
        };
        self.run(window, cx, work, |this, result, window, cx| {
            // On a full failure `fail` shows the error and the pasted text stays so it can be corrected.
            if let Some((status, rest)) = this.fail(result) {
                let text = rest.clone().unwrap_or_default();
                this.settings.import.update(cx, |state, cx| state.set_value(text, window, cx));
                if rest.is_some() {
                    this.error = status;
                } else {
                    this.settings.status = status;
                }
            }
            this.load_connections(window, cx);
        });
    }

    fn save_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut body = self.config.clone();
        let panel = &self.settings;
        body["reasoning"] = json!(selected(&panel.reasoning, cx).unwrap_or("medium"));
        body["whisper_model"] = json!(selected(&panel.whisper, cx).unwrap_or("small"));
        body["language"] = json!(selected(&panel.language, cx).unwrap_or("en"));
        self.settings.saving = true;
        self.run(
            window,
            cx,
            move |api| Ok((api.json(Method::PUT, "/settings", Some(body))?, api.get("/models")?)),
            |this, result, _, _| {
                this.settings.saving = false;
                if let Some((config, models)) = this.fail(result) {
                    // The language settles which voice reads an ambiguous reply: fetch recordings again.
                    if config["language"] != this.config["language"] {
                        this.sounds.retain(|key, _| !key.starts_with("voice-"));
                    }
                    this.config = config;
                    this.models = models;
                    this.settings.open = false;
                }
            },
        );
    }

    fn set_theme(&mut self, theme: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.theme = theme.to_string();
        let file = &self.settings.theme_file;
        // The data folder may not exist yet while the backend is still starting for the first time.
        if let Err(error) = file.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(file, theme)) {
            self.error = format!("Your theme choice could not be saved: {error}");
        }
        self.apply_theme(window, cx);
    }

    /// Deletes the current chat or the whole workspace, then starts clean.
    fn remove(&mut self, all: bool, window: &mut Window, cx: &mut Context<Self>) {
        // The confirmed chat, never whichever chat happens to be open when the request leaves.
        let active = self.settings.confirm_delete.clone();
        let deleted = active.clone();
        self.settings.working = true;
        self.run(
            window,
            cx,
            move |api| match (all, active) {
                (true, _) => api.post("/privacy/erase", Some(json!({"confirmation": ERASE}))),
                (false, Some(chat)) => api.json(Method::DELETE, &format!("/chats/{chat}"), None),
                (false, None) => Ok(Value::Null),
            },
            move |this, result, window, cx| {
                this.settings.working = false;
                if this.fail(result).is_none() {
                    return;
                }
                this.settings.open = false;
                this.settings.confirm_delete = None;
                this.settings.erase.update(cx, |state, cx| state.set_value("", window, cx));
                if !all && this.active != deleted {
                    // Another conversation is already on screen; keep it.
                    return this.refresh(window, cx);
                }
                // The deleted conversation leaves the screen, with its in-memory images and recordings.
                this.images.clear();
                this.sounds.clear();
                if !all && this.selecting.is_some() && this.selecting != deleted {
                    // Another one is still opening: leave an empty view it will fill (or stay empty if it fails).
                    this.active = None;
                    this.messages.clear();
                    this.sources.clear();
                    this.error.clear();
                    this.approval = None;
                    this.recoverable = None;
                } else {
                    this.new_chat(window, cx);
                }
                this.refresh(window, cx);
            },
        );
    }

    fn render_connections(&mut self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().colors;
        let panel = &self.settings;
        // A delete or erase also locks connections: an erase must not race a save that re-adds credentials.
        let working = panel.connections_busy || panel.working;
        let http = selected(&panel.transport, cx).unwrap_or("http") == "http";
        let can_save = !text(&panel.name, cx).is_empty() && !text(&panel.address, cx).is_empty();
        let can_import = !panel.import.read(cx).value().trim().is_empty();
        let mut section = v_flex()
            .gap_2()
            .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child("Connected tools"))
            .child(div().text_sm().text_color(theme.muted_foreground).child(
                "Add an MCP connection to work with your own tools. MacBot shows the proposed action and asks you to approve every call.",
            ))
            .child(
                Button::new("browse-mcp")
                    .outline()
                    .small()
                    .icon(IconName::ExternalLink)
                    .label("Browse public MCP servers")
                    .on_click(|_, _, cx| open_link("https://github.com/mcp", cx)),
            );
        for server in panel.servers.clone() {
            let id = server["id"].as_str().unwrap_or_default().to_string();
            let workspace = server["transport"] == "workspace";
            let trusted = server["trusted"] == true;
            let enabled = server["enabled"] == true;
            let mut actions = h_flex().gap_1().child(
                Button::new(SharedString::from(format!("inspect-{id}")))
                    .small()
                    .label("Inspect tools")
                    .disabled(working || (!workspace && !trusted))
                    .on_click(cx.listener({
                        let id = id.clone();
                        move |this, _, window, cx| {
                            let path = format!("/mcp/servers/{id}/inspect");
                            this.connection_action(window, cx, move |api| {
                                let result = api.post(&path, None)?;
                                let tools: Vec<&str> = result["tools"].as_array().into_iter().flatten().filter_map(|t| t["name"].as_str()).collect();
                                Ok(if tools.is_empty() { "This connection has no tools.".into() } else { format!("Available tools: {}", tools.join(", ")) })
                            });
                        }
                    })),
            );
            actions = actions.child(
                Button::new(SharedString::from(format!("toggle-{id}")))
                    .small()
                    .label(if enabled { "Disable" } else { "Enable" })
                    .disabled(working || (!enabled && !workspace && !trusted))
                    .on_click(cx.listener({
                        let server = server.clone();
                        move |this, _, window, cx| {
                            let mut body = server.clone();
                            body["enabled"] = json!(!enabled);
                            let path = format!("/mcp/servers/{}", body["id"].as_str().unwrap_or_default());
                            this.connection_action(window, cx, move |api| api.json(Method::PUT, &path, Some(body)).map(|_| String::new()));
                        }
                    })),
            );
            if id != "workspace" {
                actions = actions
                    .child(Button::new(SharedString::from(format!("edit-{id}"))).small().label("Edit").disabled(working).on_click(cx.listener({
                        let server = server.clone();
                        move |this, _, window, cx| this.edit_server(&server, window, cx)
                    })))
                    .child(Button::new(SharedString::from(format!("remove-{id}"))).small().danger().label("Remove").disabled(working).on_click(
                        cx.listener({
                            let path = format!("/mcp/servers/{id}");
                            move |this, _, window, cx| {
                                let path = path.clone();
                                this.connection_action(window, cx, move |api| api.json(Method::DELETE, &path, None).map(|_| String::new()));
                            }
                        }),
                    ));
            }
            let mut card = v_flex()
                .gap_2()
                .p_3()
                .rounded_lg()
                .border_1()
                .border_color(theme.border)
                .child(
                    h_flex()
                        .justify_between()
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(server["name"].as_str().unwrap_or_default().to_string()))
                        .child(div().text_xs().text_color(theme.muted_foreground).child(if enabled { "Enabled" } else { "Disabled" })),
                )
                .child(actions);
            if !workspace {
                card = card.child(
                    Checkbox::new(SharedString::from(format!("trust-{id}")))
                        .label("I trust this server and allow MacBot to connect.")
                        .checked(trusted)
                        .disabled(working)
                        .on_change(cx.listener({
                            let server = server.clone();
                            move |this, checked: &bool, window, cx| {
                                let mut body = server.clone();
                                body["trusted"] = json!(*checked);
                                body["enabled"] = json!(*checked && enabled);
                                let path = format!("/mcp/servers/{}", body["id"].as_str().unwrap_or_default());
                                this.connection_action(window, cx, move |api| api.json(Method::PUT, &path, Some(body)).map(|_| String::new()));
                            }
                        })),
                );
            }
            section = section.child(card);
        }
        section = section
            .child(div().text_xs().text_color(theme.muted_foreground).child(
                "The built-in connection stays inside your MacBot workspace. An external local server runs with your Windows permissions, including during tool inspection. A remote server receives the arguments you approve. Trust its publisher before connecting.",
            ))
            .child(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded_lg()
                    .bg(theme.background)
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(if panel.editing.is_some() { "Edit connection" } else { "Add your connection" }))
                    .child(label("Connection name"))
                    .child(Input::new(&panel.name))
                    .child(label("Connection type"))
                    .child(Select::new(&panel.transport).small())
                    .child(label(if http { "MCP endpoint URL (Streamable HTTP)" } else { "Program command" }))
                    .child(Input::new(&panel.address))
                    .when(!http, |form| {
                        form.child(label("Arguments (JSON list)"))
                            .child(Input::new(&panel.arguments))
                            .child(label("Working folder (optional)"))
                            .child(Input::new(&panel.cwd))
                    })
                    .child(label(if http { "Headers (JSON; optional credentials)" } else { "Environment variables (JSON; optional credentials)" }))
                    .child(Input::new(&panel.credentials))
                    .child(div().text_xs().text_color(theme.muted_foreground).child(
                        "Credentials are encrypted for your Windows profile. Re-enter them after moving to a different user or computer.",
                    ))
                    .child(
                        Checkbox::new("trust-new")
                            .label("I trust this server's publisher and permissions.")
                            .checked(panel.trusted)
                            .on_change(cx.listener(|this, checked: &bool, _, cx| {
                                this.settings.trusted = *checked;
                                cx.notify();
                            })),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("save-connection")
                                    .primary()
                                    .small()
                                    .label(if panel.editing.is_some() { "Save changes" } else { "Save connection" })
                                    .disabled(working || !can_save)
                                    .on_click(cx.listener(|this, _, window, cx| this.save_connection(window, cx))),
                            )
                            .when(panel.editing.is_some(), |row| {
                                row.child(Button::new("cancel-edit").small().label("Cancel edit").on_click(cx.listener(|this, _, window, cx| {
                                    this.reset_form(window, cx);
                                    cx.notify();
                                })))
                            }),
                    ),
            )
            .child(label("Paste an existing MCP configuration"))
            .child(Textarea::new(&panel.import))
            .child(
                Button::new("import-connection")
                    .small()
                    .label(if working { "Connecting…" } else { "Add connection" })
                    .disabled(working || !can_import)
                    .on_click(cx.listener(|this, _, window, cx| this.import_connection(window, cx))),
            );
        if !panel.status.is_empty() {
            section = section.child(div().text_sm().text_color(theme.primary).child(panel.status.clone()));
        }
        section
    }

    fn render_privacy(&mut self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().colors;
        let panel = &self.settings;
        let privacy = &panel.privacy;
        let can_erase = text(&panel.erase, cx) == ERASE && !panel.working && !panel.connections_busy;
        let mut section = v_flex()
            .gap_2()
            .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child("Your data & privacy"))
            .child(div().text_sm().text_color(theme.muted_foreground).child(
                "Your conversations, attachments, recordings and generated files stay in your Data folder. MacBot has no analytics or automatic uploads. This folder is not encrypted; anyone with access to it can read your files.",
            ))
            .child(div().text_sm().text_color(theme.muted_foreground).child(
                "Web research sends search queries to a search provider. External MCP services receive the arguments you approve. Model hosts receive download requests; they do not receive your conversations.",
            ));
        if let Some(directory) = privacy["directory"].as_str() {
            let directory = directory.to_string();
            section = section
                .child(div().text_xs().child(format!(
                    "{} conversations · {} attachments",
                    privacy["conversations"], privacy["attachments"]
                )))
                .child(div().p_2().rounded_md().bg(theme.background).text_xs().font_family("Consolas").child(directory.clone()))
                .child(Button::new("copy-location").small().icon(IconName::Copy).label("Copy folder location").on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(directory.clone()))
                }));
        }
        if let Some(active) = self.active.clone() {
            section = section.child(if panel.confirm_delete.as_ref() == Some(&active) {
                v_flex()
                    .gap_2()
                    .child(div().text_sm().child(
                        "Delete this conversation, its attachments and generated files? Shared files and your tool workspace are kept.",
                    ))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(Button::new("confirm-delete").small().danger().label("Delete conversation").disabled(panel.working || panel.connections_busy).on_click(
                                cx.listener(|this, _, window, cx| this.remove(false, window, cx)),
                            ))
                            .child(Button::new("keep-chat").small().label("Keep it").on_click(cx.listener(|this, _, _, cx| {
                                this.settings.confirm_delete = None;
                                cx.notify();
                            }))),
                    )
            } else {
                v_flex().child(Button::new("delete-chat").small().outline().label("Delete current conversation").on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.settings.confirm_delete = Some(active.clone());
                        cx.notify();
                    },
                )))
            });
        }
        section
            .child(div().pt_2().font_weight(FontWeight::SEMIBOLD).child("Erase your personal workspace"))
            .child(div().text_sm().text_color(theme.muted_foreground).child(
                "This removes conversations, uploads, generated files, workspace files and connections. Downloaded public models stay available. Runtime logs and backups may retain filenames; this does not guarantee secure disk erasure.",
            ))
            .child(label("Type ERASE MY WORKSPACE"))
            .child(Input::new(&panel.erase))
            .child(
                Button::new("erase")
                    .small()
                    .danger()
                    .label(if panel.working { "Erasing…" } else { "Erase workspace" })
                    .disabled(!can_erase)
                    .on_click(cx.listener(|this, _, window, cx| this.remove(true, window, cx))),
            )
    }

    pub(crate) fn render_settings(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().colors;
        let model_ready = self.models["available"] == true;
        let capability_names = |id: &str| match id {
            "embedding" => "Multimodal search",
            "image" => "Image creation",
            "voice" => "Voice creation",
            "whisper" => "Speech recognition",
            "reranker" => "Document search ranking",
            "ocr" => "Text in images",
            "chat" => "Conversation",
            _ => "Evidence review",
        };
        let capabilities = self.settings.capabilities["models"].as_array().cloned().unwrap_or_default();
        let current = self.settings.theme.clone();
        let section = || v_flex().gap_2().py_4().border_b_1().border_color(theme.border);
        let mut themes = h_flex().gap_1();
        for (value, title) in [("system", "Match Windows"), ("light", "Light"), ("dark", "Dark")] {
            themes = themes.child(
                Button::new(value)
                    .small()
                    .label(title)
                    .toggled(current == value)
                    .on_click(cx.listener(move |this, _, window, cx| this.set_theme(value, window, cx))),
            );
        }
        let connections = self.render_connections(cx);
        let privacy = self.render_privacy(cx);
        let panel = &self.settings;
        div()
            .id("settings-scrim")
            .absolute()
            .inset_0()
            .bg(gpui_kit::black().opacity(0.45))
            .flex()
            .items_center()
            .justify_center()
            .on_click(cx.listener(|this, _, _, cx| {
                this.settings.open = false;
                cx.notify();
            }))
            .child(
                v_flex()
                    .id("settings")
                    .w(px(660.))
                    .max_h(relative(0.9))
                    .rounded_2xl()
                    .bg(theme.popover)
                    .border_1()
                    .border_color(theme.border)
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        h_flex()
                            .justify_between()
                            .px_6()
                            .py_4()
                            .border_b_1()
                            .border_color(theme.border)
                            .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child("Settings"))
                            .child(Button::new("close-settings").ghost().icon(IconName::Close).tooltip("Close settings").on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.settings.open = false;
                                    cx.notify();
                                },
                            ))),
                    )
                    .child(
                        v_flex()
                            .id("settings-body")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .px_6()
                            .when(!self.error.is_empty(), |body| {
                                body.child(div().mt_4().p_3().rounded_lg().text_sm().text_color(theme.danger).bg(theme.danger.opacity(0.12)).child(self.error.clone()))
                            })
                            .child(
                                section()
                                    .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child("Conversation model"))
                                    .child(div().text_sm().text_color(theme.muted_foreground).child("Your models run on this device. No paid model APIs."))
                                    .child(
                                        h_flex()
                                            .gap_2()
                                            .child(div().size_2().rounded_full().bg(if model_ready { theme.success } else { theme.muted_foreground }))
                                            .child(div().text_sm().child(if model_ready { "MacBot 4B · Ready on this PC" } else { "MacBot 4B · Preparation needed" })),
                                    ),
                            )
                            .child(
                                section()
                                    .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child("Appearance"))
                                    .child(div().text_sm().text_color(theme.muted_foreground).child("Changes apply right away on this PC."))
                                    .child(themes),
                            )
                            .child(
                                section()
                                    .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child("Thinking"))
                                    .child(label("Reasoning level"))
                                    .child(Select::new(&panel.reasoning).small()),
                            )
                            .child(
                                section()
                                    .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child("Speech to text"))
                                    .child(div().text_sm().text_color(theme.muted_foreground).child(
                                        "Dictation becomes an editable message. Audio attachments remain in your conversation.",
                                    ))
                                    .child(
                                        h_flex()
                                            .gap_4()
                                            .child(v_flex().flex_1().gap_1().child(label("Whisper model")).child(Select::new(&panel.whisper).small()))
                                            .child(v_flex().flex_1().gap_1().child(label("Audio language")).child(Select::new(&panel.language).small())),
                                    )
                                    .child(div().text_xs().text_color(theme.muted_foreground).child(
                                        "Dictation records up to two minutes. Audio files support up to ten minutes and 20 MB. Your recordings are processed locally.",
                                    )),
                            )
                            .child(
                                section()
                                    .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child("Your creative toolkit"))
                                    .child(div().text_sm().text_color(theme.muted_foreground).child(
                                        "Search your text and media, create images, and record a voice in Spanish or English. Everything runs on this PC.",
                                    ))
                                    .children(capabilities.iter().map(|model| {
                                        h_flex()
                                            .justify_between()
                                            .text_sm()
                                            .child(capability_names(model["id"].as_str().unwrap_or_default()))
                                            .child(div().text_color(theme.muted_foreground).child(if model["ready"] == true {
                                                "Ready on this device"
                                            } else {
                                                "Downloads when needed"
                                            }))
                                    }))
                                    .when(capabilities.is_empty(), |list| list.child(div().text_sm().child("Checking your models…"))),
                            )
                            .child(section().child(connections))
                            .child(v_flex().py_4().child(privacy)),
                    )
                    .child(
                        h_flex()
                            .justify_between()
                            .px_6()
                            .py_4()
                            .border_t_1()
                            .border_color(theme.border)
                            .child(Button::new("refresh").ghost().label("Refresh connection").on_click(cx.listener(|this, _, window, cx| this.refresh(window, cx))))
                            .child(
                                Button::new("save-settings")
                                    .primary()
                                    .icon(IconName::Check)
                                    .label(if panel.saving { "Saving…" } else { "Save settings" })
                                    .disabled(panel.saving)
                                    .on_click(cx.listener(|this, _, window, cx| this.save_settings(window, cx))),
                            ),
                    ),
            )
    }
}
