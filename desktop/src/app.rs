//! The MacBot window: preparation screen, conversations, composer and settings.
use crate::{
    api::{background, Api},
    audio::{self, Speaker},
    runtime::Runtime,
};
use futures::StreamExt;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{
    button::{Button, ButtonVariants},
    h_flex,
    input::{Input, InputEvent, InputState, Textarea, TextareaState},
    select::{Select, SelectEvent, SelectItem, SelectState},
    text::TextView,
    v_flex, ActiveTheme, Disableable, Icon, IconName, Selectable, Sizable, Theme, ThemeMode,
};
use gpui_kit::{prelude::FluentBuilder, *};
use reqwest::Method;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{atomic::AtomicBool, Arc},
    time::Duration,
};

actions!(macbot, [OpenSettings, NewConversation, CloseSettings]);

pub const ESSENTIAL_MODELS: [&str; 6] = ["chat", "voice", "whisper", "embedding", "verifier", "image"];
const MODES: [(&str, &str); 8] = [
    ("chat", "Chat"),
    ("research", "Deep Research"),
    ("image", "Create image"),
    ("audio", "Create audio"),
    ("spreadsheet", "Create spreadsheet"),
    ("presentation", "Create slides"),
    ("document", "Create document"),
    ("tools", "Connected tools"),
];

#[derive(Deserialize, Clone, Default)]
#[serde(default)]
pub struct Chat {
    pub id: String,
    pub title: String,
}

#[derive(Deserialize, Clone, Default)]
#[serde(default)]
pub struct Source {
    pub id: Value,
    pub url: String,
    pub title: String,
    pub status: String,
    pub kind: Option<String>,
    pub tag: Option<String>,
    pub filename: Option<String>,
    pub document_id: Option<String>,
}

#[derive(Deserialize, Clone, Default)]
#[serde(default)]
pub struct Artifact {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub metadata: Value,
}

#[derive(Deserialize, Clone, Default)]
#[serde(default)]
pub struct Message {
    pub id: String,
    pub role: String,
    pub content: String,
    pub sources: Vec<Source>,
    pub artifacts: Vec<Artifact>,
}

#[derive(Deserialize, Clone)]
pub struct Upload {
    pub id: String,
    pub name: String,
}

#[derive(Clone)]
pub struct Choice {
    pub value: &'static str,
    pub title: SharedString,
    pub disabled: bool,
}

impl SelectItem for Choice {
    type Value = &'static str;
    fn title(&self) -> SharedString {
        self.title.clone()
    }
    fn value(&self) -> &Self::Value {
        &self.value
    }
    fn disabled(&self) -> bool {
        self.disabled
    }
}

pub fn choices(items: &[(&'static str, &str)]) -> Vec<Choice> {
    items
        .iter()
        .map(|(value, title)| Choice { value, title: SharedString::from(title.to_string()), disabled: false })
        .collect()
}

pub type ChoiceSelect = Entity<SelectState<Vec<Choice>>>;

pub fn open_link(url: &str, cx: &mut App) {
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        cx.open_url(url);
    }
}

fn downloads() -> PathBuf {
    PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()).join("Downloads")
}

fn decode_image(bytes: Vec<u8>) -> Arc<Image> {
    let format = if bytes.starts_with(&[0xFF, 0xD8]) {
        ImageFormat::Jpeg
    } else if bytes.len() > 12 && &bytes[8..12] == b"WEBP" {
        ImageFormat::Webp
    } else {
        ImageFormat::Png
    };
    Arc::new(Image::from_bytes(format, bytes))
}

/// The brand mark: four petals whose square corners meet in the middle.
pub fn mark(size: f32, color: Hsla) -> Div {
    let petal = (size - size / 12.) / 2.;
    let round = px(petal / 2.);
    let tight = px(size / 8.);
    let piece = |tl: Pixels, tr: Pixels, br: Pixels, bl: Pixels| {
        div()
            .size(px(petal))
            .bg(color)
            .rounded_tl(tl)
            .rounded_tr(tr)
            .rounded_br(br)
            .rounded_bl(bl)
    };
    v_flex()
        .flex_none()
        .size(px(size))
        .gap(px(size / 12.))
        .child(
            h_flex()
                .gap(px(size / 12.))
                .child(piece(round, round, tight, round))
                .child(piece(round, round, round, tight)),
        )
        .child(
            h_flex()
                .gap(px(size / 12.))
                .child(piece(round, tight, round, round))
                .child(piece(tight, round, round, round)),
        )
}

pub fn brand(cx: &mut App) {
    let dark = cx.theme().is_dark();
    Theme::update(cx, |theme| {
        let (bg, surface, text, muted, accent, hover, line) = if dark {
            (0x131917, 0x19211f, 0xeeeae3, 0xa6aea8, 0xe8bb98, 0xf2cbad, rgba(0xffffff17))
        } else {
            (0xebe5db, 0xf6f2eb, 0x1f2422, 0x59615c, 0xe3ae86, 0xd99d70, rgba(0x2a221d1c))
        };
        let ink: Hsla = rgb(0x2a221d).into();
        theme.background = rgb(bg).into();
        theme.foreground = rgb(text).into();
        theme.muted_foreground = rgb(muted).into();
        theme.muted = rgb(surface).into();
        theme.popover = rgb(surface).into();
        theme.sidebar = rgb(surface).into();
        theme.sidebar_foreground = rgb(text).into();
        theme.sidebar_border = line.into();
        theme.border = line.into();
        theme.input = line.into();
        theme.primary = rgb(accent).into();
        theme.primary_hover = rgb(hover).into();
        theme.primary_active = rgb(hover).into();
        theme.primary_foreground = ink;
        theme.button_primary = rgb(accent).into();
        theme.button_primary_hover = rgb(hover).into();
        theme.button_primary_active = rgb(hover).into();
        theme.button_primary_foreground = ink;
        theme.ring = rgb(accent).into();
        theme.caret = rgb(accent).into();
    });
}

pub struct MacBot {
    pub(crate) api: Api,
    pub(crate) runtime: Arc<Runtime>,
    focus: FocusHandle,
    // Preparation
    pub(crate) engines: crate::bootstrap::Progress,
    pub(crate) preparation: Value,
    pub(crate) setup_error: String,
    pub(crate) setup_started: bool,
    pub(crate) setup_pending: bool,
    pub(crate) workspace_ready: bool,
    capabilities_seen: String,
    // Workspace
    pub(crate) chats: Vec<Chat>,
    pub(crate) active: Option<String>,
    /// The conversation being opened; sending waits until it arrives.
    pub(crate) selecting: Option<String>,
    pub(crate) messages: Vec<Message>,
    pub(crate) config: Value,
    pub(crate) models: Value,
    pub(crate) connected: bool,
    pub(crate) connecting: bool,
    pub(crate) busy: bool,
    job: Option<String>,
    cancel_requested: bool,
    draft: String,
    stage: String,
    pub(crate) sources: Vec<Source>,
    uploads: Vec<Upload>,
    uploading: bool,
    pub(crate) error: String,
    pub(crate) approval: Option<(String, Value)>,
    pub(crate) recoverable: Option<String>,
    recording: Option<Arc<AtomicBool>>,
    transcribing: bool,
    mode: &'static str,
    composer: Entity<TextareaState>,
    search: Entity<InputState>,
    mode_select: ChoiceSelect,
    scroll: ScrollHandle,
    open_sources: HashSet<String>,
    pub(crate) images: HashMap<String, Arc<Image>>,
    loading_images: HashSet<String>,
    speaker: Speaker,
    pub(crate) sounds: HashMap<String, Vec<u8>>,
    preparing_voice: HashSet<String>,
    pub(crate) settings: crate::settings::SettingsPanel,
    _subscriptions: Vec<Subscription>,
}

impl MacBot {
    pub fn new(runtime: Arc<Runtime>, data: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let composer = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 8)
                .submit_on_enter(true)
                .placeholder("Ask, attach a file or describe what to create")
        });
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search conversations"));
        let mode_select = cx.new(|cx| SelectState::new(choices(&MODES), Some(Default::default()), window, cx));
        let mut subscriptions = vec![
            cx.subscribe_in(&composer, window, |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { shift: false, .. } = event {
                    this.send(window, cx);
                }
            }),
            cx.subscribe(&search, |_, _, _: &InputEvent, cx| cx.notify()),
            cx.subscribe(&mode_select, |this, _, event: &SelectEvent<Vec<Choice>>, cx| {
                let SelectEvent::Confirm(Some(value)) = event else { return };
                this.mode = value;
                cx.notify();
            }),
            cx.observe_window_appearance(window, |this, window, cx| {
                if this.settings.theme == "system" {
                    Theme::sync_system_appearance(Some(window), cx);
                    brand(cx);
                }
            }),
        ];
        let settings = crate::settings::SettingsPanel::new(&data, window, cx, &mut subscriptions);
        let mut this = Self {
            api: Api::new(runtime.clone()),
            runtime,
            focus: cx.focus_handle(),
            engines: Default::default(),
            preparation: Value::Null,
            setup_error: String::new(),
            setup_started: false,
            setup_pending: false,
            workspace_ready: false,
            capabilities_seen: String::new(),
            chats: Vec::new(),
            active: None,
            selecting: None,
            messages: Vec::new(),
            config: json!({"model": "macbot-4b", "reasoning": "medium", "whisper_model": "small", "language": "en"}),
            models: json!({"available": false, "models": []}),
            connected: false,
            connecting: true,
            busy: false,
            job: None,
            cancel_requested: false,
            draft: String::new(),
            stage: String::new(),
            sources: Vec::new(),
            uploads: Vec::new(),
            uploading: false,
            error: String::new(),
            approval: None,
            recoverable: None,
            recording: None,
            transcribing: false,
            mode: "chat",
            composer,
            search,
            mode_select,
            scroll: ScrollHandle::new(),
            open_sources: HashSet::new(),
            images: HashMap::new(),
            loading_images: HashSet::new(),
            speaker: Speaker::default(),
            sounds: HashMap::new(),
            preparing_voice: HashSet::new(),
            settings,
            _subscriptions: subscriptions,
        };
        this.apply_theme(window, cx);
        this.poll_preparation(window, cx);
        this
    }

    /// Runs blocking API work off the UI thread, then hands the result back to the view.
    pub(crate) fn run<T: Send + 'static>(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        work: impl FnOnce(Api) -> Result<T, String> + Send + 'static,
        done: impl FnOnce(&mut Self, Result<T, String>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let api = self.api.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = background(move || work(api)).await;
            this.update_in(cx, |this, window, cx| {
                done(this, result, window, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn fail<T>(&mut self, result: Result<T, String>) -> Option<T> {
        result.map_err(|error| self.error = error).ok()
    }

    pub(crate) fn ready(&self, feature: &str) -> bool {
        self.preparation["capabilities"][feature].as_bool() == Some(true)
    }

    fn model_installed(&self) -> bool {
        let model = self.config["model"].as_str().unwrap_or_default();
        self.models["models"]
            .as_array()
            .is_some_and(|models| models.iter().any(|item| item["name"].as_str() == Some(model)))
    }

    pub(crate) fn apply_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.settings.theme.as_str() {
            "light" => Theme::change(ThemeMode::Light, Some(window), cx),
            "dark" => Theme::change(ThemeMode::Dark, Some(window), cx),
            _ => Theme::sync_system_appearance(Some(window), cx),
        }
        brand(cx);
    }

    /// Follows engine preparation, then model downloads, for as long as the window lives.
    fn poll_preparation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let api = self.api.clone();
        let runtime = self.runtime.clone();
        cx.spawn_in(window, async move |this, cx| loop {
            let engines = runtime.bootstrap.progress.lock().unwrap().clone();
            let engines_ready = engines.status == "ready";
            if this
                .update(cx, |this, cx| {
                    this.engines = engines;
                    cx.notify();
                })
                .is_err()
            {
                break;
            }
            let mut delay = 1;
            if engines_ready {
                let api = api.clone();
                let result = background(move || api.quick(Method::GET, "/setup")).await;
                let Ok(status) = this.update_in(cx, |this, window, cx| this.apply_preparation(result, window, cx)) else {
                    break;
                };
                delay = if status == "ready" { 15 } else { 2 };
            }
            cx.background_executor().timer(Duration::from_secs(delay)).await;
        })
        .detach();
    }

    fn apply_preparation(&mut self, result: Result<Value, String>, window: &mut Window, cx: &mut Context<Self>) -> String {
        let value = match result {
            Ok(value) => value,
            Err(error) => {
                self.setup_error = error;
                cx.notify();
                return String::new();
            }
        };
        self.preparation = value;
        let status = self.preparation["status"].as_str().unwrap_or_default().to_string();
        // A failed start leaves the backend "waiting"; its error stays on screen beside Start until a start works.
        if status != "waiting" {
            self.setup_error.clear();
        }
        if status == "waiting" && !self.setup_started {
            self.setup_started = true;
            self.run(window, cx, |api| api.quick(Method::POST, "/setup"), |this, result, _, _| {
                if let Err(error) = result {
                    this.setup_error = error;
                }
            });
        }
        // Chat is enough to start; the other features unlock one by one and show "Preparing" until then.
        if !self.workspace_ready && self.model_ready("chat") {
            self.workspace_ready = true;
            self.refresh(window, cx);
            self.composer.update(cx, |state, cx| state.focus(window, cx));
        }
        let seen = self.preparation["capabilities"].to_string();
        if seen != self.capabilities_seen {
            self.capabilities_seen = seen;
            if self.ready("chat") && !self.model_installed() {
                self.run(window, cx, |api| api.get("/models"), |this, result, _, _| {
                    if let Some(models) = this.fail(result) {
                        this.models = models;
                    }
                });
            }
            let items = MODES
                .iter()
                .map(|(value, title)| {
                    let ready = self.ready(value);
                    Choice {
                        value,
                        title: if ready { title.to_string() } else { format!("{title} · Preparing") }.into(),
                        disabled: !ready,
                    }
                })
                .collect();
            let mode = self.mode;
            self.mode_select.update(cx, |select, cx| {
                select.set_items(items, window, cx);
                select.set_selected_value(&mode, window, cx);
            });
        }
        cx.notify();
        status
    }

    pub(crate) fn model_ready(&self, id: &str) -> bool {
        self.preparation["models"]
            .as_array()
            .is_some_and(|models| models.iter().any(|m| m["id"].as_str() == Some(id) && m["ready"] == true))
    }

    pub(crate) fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.connecting = true;
        self.run(
            window,
            cx,
            |api| Ok((api.get("/chats")?, api.get("/settings")?, api.get("/models")?)),
            |this, result, _, _| {
                this.connecting = false;
                let Some((chats, config, models)) = this.fail(result) else {
                    this.connected = false;
                    return;
                };
                this.chats = serde_json::from_value(chats).unwrap_or_default();
                this.config = config;
                this.models = models;
                this.connected = true;
            },
        );
    }

    fn set_mode(&mut self, mode: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        self.mode = mode;
        self.mode_select.update(cx, |select, cx| select.set_selected_value(&mode, window, cx));
    }

    fn set_prompt(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.composer.update(cx, |state, cx| {
            state.set_value(text.to_string(), window, cx);
            state.focus(window, cx);
        });
    }

    fn prompt(&self, cx: &App) -> String {
        self.composer.read(cx).value().trim().to_string()
    }

    /// Keeps following new output only while the reader is already at the end.
    fn follow_bottom(&self) {
        let offset = self.scroll.offset();
        let max = self.scroll.max_offset();
        if max.y + offset.y < px(80.) {
            self.scroll.scroll_to_bottom();
        }
    }

    fn set_messages(&mut self, messages: Vec<Message>, window: &mut Window, cx: &mut Context<Self>) {
        self.messages = messages;
        let wanted: Vec<String> = self
            .messages
            .iter()
            .flat_map(|message| &message.artifacts)
            .filter(|artifact| artifact.kind == "image")
            .map(|artifact| artifact.id.clone())
            .filter(|id| !self.images.contains_key(id) && !self.loading_images.contains(id))
            .collect();
        for id in wanted {
            self.loading_images.insert(id.clone());
            let path = format!("/artifacts/{id}");
            self.run(window, cx, move |api| api.bytes(Method::GET, &path), move |this, result, _, _| {
                this.loading_images.remove(&id);
                if let Some(bytes) = this.fail(result) {
                    this.images.insert(id, decode_image(bytes));
                }
            });
        }
    }

    pub(crate) fn new_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.active = None;
        self.selecting = None;
        self.messages.clear();
        self.uploads.clear();
        self.sources.clear();
        self.draft.clear();
        self.error.clear();
        self.approval = None;
        self.recoverable = None;
        self.set_prompt("", window, cx);
        cx.notify();
    }

    fn select_chat(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let path = format!("/chats/{id}");
        self.selecting = Some(id.clone());
        self.run(
            window,
            cx,
            move |api| {
                let conversation = api.get(&path)?;
                let last = conversation["jobs"][0].clone();
                let pending = if last["status"] == "awaiting_approval" {
                    Some(api.get(&format!("/runs/{}", last["id"].as_str().unwrap_or_default()))?)
                } else {
                    None
                };
                Ok((conversation, pending))
            },
            move |this, result, window, cx| {
                // Only the latest click counts; an earlier, slower response is dropped.
                if this.selecting.as_ref() != Some(&id) {
                    return;
                }
                this.selecting = None;
                let Some((conversation, pending)) = this.fail(result) else { return };
                let messages = serde_json::from_value(conversation["messages"].clone()).unwrap_or_default();
                this.active = Some(id);
                this.set_messages(messages, window, cx);
                this.scroll.scroll_to_bottom();
                this.sources.clear();
                this.draft.clear();
                this.uploads.clear();
                let last = &conversation["jobs"][0];
                let status = last["status"].as_str().unwrap_or_default();
                let job = last["id"].as_str().unwrap_or_default().to_string();
                this.recoverable = ["interrupted", "failed"].contains(&status).then(|| job.clone());
                this.approval = pending.map(|run| (job, run["result"]["proposal"].clone()));
                this.error = if status == "interrupted" {
                    "The last task was interrupted. Resume it or send a new message.".into()
                } else {
                    String::new()
                };
            },
        );
    }

    fn can_send(&self, cx: &App) -> bool {
        // Settings covers the composer, and a send while a chat is still opening would go to the previous one.
        !self.busy
            && !self.settings.open
            && self.selecting.is_none()
            && !self.uploading
            && self.recording.is_none()
            && !self.transcribing
            && self.connected
            && self.ready(self.mode)
            && self.model_installed()
            && !self.prompt(cx).is_empty()
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_send(cx) {
            return;
        }
        let text = self.prompt(cx);
        self.cancel_requested = false;
        self.error.clear();
        self.busy = true;
        self.draft.clear();
        self.sources.clear();
        self.approval = None;
        self.recoverable = None;
        self.stage = "Connecting to MacBot".into();
        self.scroll.scroll_to_bottom();
        let api = self.api.clone();
        let active = self.active.clone();
        let body = json!({
            "prompt": text,
            "mode": self.mode,
            "model": self.config["model"],
            "reasoning": self.config["reasoning"],
            "uploads": self.uploads.iter().map(|upload| upload.id.clone()).collect::<Vec<_>>(),
        });
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let outcome = async {
                let chat = match active {
                    Some(chat) => chat,
                    None => {
                        let api = api.clone();
                        let created = background(move || api.post("/chats", None)).await?;
                        let chat = created["id"].as_str().unwrap_or_default().to_string();
                        let title = text.clone();
                        let id = chat.clone();
                        this.update(cx, |this, cx| {
                            // Show the conversation right away; the refreshed list replaces this title later.
                            this.chats.insert(0, Chat { id: id.clone(), title });
                            this.active = Some(id);
                            cx.notify();
                        })
                        .map_err(|e| e.to_string())?;
                        chat
                    }
                };
                let mut body = body;
                body["chat_id"] = json!(chat);
                let request = api.clone();
                let run = background(move || request.post("/runs", Some(body))).await?;
                let run = run["id"].as_str().unwrap_or_default().to_string();
                let cancel = this
                    .update_in(cx, |this, window, cx| {
                        this.job = Some(run.clone());
                        this.set_prompt("", window, cx);
                        this.uploads.clear();
                        this.messages.push(Message {
                            id: uuid::Uuid::new_v4().to_string(),
                            role: "user".into(),
                            content: text.clone(),
                            ..Default::default()
                        });
                        cx.notify();
                        this.cancel_requested
                    })
                    .map_err(|e| e.to_string())?;
                if cancel {
                    let request = api.clone();
                    let path = format!("/runs/{run}/cancel");
                    background(move || request.post(&path, None)).await?;
                }
                follow(&this, cx, &api, &run, Some(&text)).await?;
                reload(&this, cx, &api, &chat).await
            }
            .await;
            this.update(cx, |this, cx| {
                if let Err(error) = outcome {
                    this.error = error;
                }
                this.busy = false;
                this.job = None;
                this.stage.clear();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn stop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_requested = true;
        if let Some(job) = self.job.clone() {
            self.run(window, cx, move |api| api.post(&format!("/runs/{job}/cancel"), None), |this, result, _, _| {
                this.fail(result);
            });
        }
    }

    fn continue_task(&mut self, run: String, approved: Option<bool>, window: &mut Window, cx: &mut Context<Self>) {
        self.busy = true;
        self.error.clear();
        self.draft.clear();
        self.job = Some(run.clone());
        self.approval = None;
        self.recoverable = None;
        self.scroll.scroll_to_bottom();
        let api = self.api.clone();
        let active = self.active.clone();
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let outcome = async {
                let request = api.clone();
                let id = run.clone();
                background(move || match approved {
                    None => request.post(&format!("/runs/{id}/resume"), None),
                    Some(approved) => request.post(&format!("/runs/{id}/approve"), Some(json!({"approved": approved}))),
                })
                .await?;
                follow(&this, cx, &api, &run, None).await?;
                match active {
                    Some(chat) => reload(&this, cx, &api, &chat).await,
                    None => Ok(()),
                }
            }
            .await;
            this.update(cx, |this, cx| {
                if let Err(error) = outcome {
                    this.error = error;
                }
                this.busy = false;
                this.draft.clear();
                this.job = None;
                this.stage.clear();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn on_event(&mut self, run: &str, event: &Value, retry: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        match event["type"].as_str().unwrap_or_default() {
            "token" => self.draft.push_str(event["text"].as_str().unwrap_or_default()),
            "stage" => self.stage = event["label"].as_str().unwrap_or("Working").to_string(),
            "sources" => self.sources = serde_json::from_value(event["sources"].clone()).unwrap_or_default(),
            "reset" => self.draft.clear(),
            "approval" if event["proposal"].is_object() => {
                self.approval = Some((run.to_string(), event["proposal"].clone()));
            }
            "error" => {
                self.error = event["message"].as_str().unwrap_or("The task could not be completed.").to_string();
                if let Some(text) = retry {
                    self.set_prompt(text, window, cx);
                }
            }
            "cancelled" => self.stage = "Task stopped".into(),
            _ => {}
        }
        self.follow_bottom();
        cx.notify();
    }

    fn pick_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await {
                this.update_in(cx, |this, window, cx| this.attach(paths, window, cx)).ok();
            }
        })
        .detach();
    }

    fn attach(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ready("attachments") {
            self.error = "File analysis is still preparing. You can chat while its model downloads.".into();
            cx.notify();
            return;
        }
        if self.busy || self.uploading || self.transcribing || self.recording.is_some() || paths.is_empty() {
            return;
        }
        if paths.len() > 5 - self.uploads.len() {
            self.error = "You can attach up to five files per message.".into();
            cx.notify();
            return;
        }
        self.uploading = true;
        self.error.clear();
        self.run(
            window,
            cx,
            move |api| {
                let mut uploaded = Vec::new();
                for path in paths {
                    match api.upload_file("/uploads", &path).and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string())) {
                        Ok(upload) => uploaded.push(upload),
                        Err(error) => return Ok((uploaded, Some(error))),
                    }
                }
                Ok((uploaded, None))
            },
            |this, result: Result<(Vec<Upload>, Option<String>), String>, window, cx| {
                this.uploading = false;
                let Some((uploaded, error)) = this.fail(result) else { return };
                this.uploads.extend(uploaded);
                if let Some(error) = error {
                    this.error = error;
                } else {
                    this.set_mode("chat", window, cx);
                }
            },
        );
    }

    fn transcribe(&mut self, name: String, audio: Result<Vec<u8>, PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ready("dictation") {
            self.error = "Speech recognition is still preparing.".into();
            return;
        }
        self.transcribing = true;
        self.error.clear();
        self.run(
            window,
            cx,
            move |api| match audio {
                Ok(bytes) => api.upload_bytes("/transcribe", &name, bytes),
                Err(path) => api.upload_file("/transcribe", &path),
            },
            |this, result, window, cx| {
                this.transcribing = false;
                let Some(result) = this.fail(result) else { return };
                let previous = this.prompt(cx);
                let heard = result["text"].as_str().unwrap_or_default();
                let joined = if previous.is_empty() { heard.to_string() } else { format!("{previous} {heard}") };
                this.set_prompt(&joined, window, cx);
            },
        );
    }

    fn pick_audio(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(mut paths))) = receiver.await {
                if let Some(path) = paths.pop() {
                    this.update_in(cx, |this, window, cx| this.transcribe(String::new(), Err(path), window, cx)).ok();
                }
            }
        })
        .detach();
    }

    fn toggle_recording(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(stop) = &self.recording {
            stop.store(true, std::sync::atomic::Ordering::Release);
            return;
        }
        if !self.ready("dictation") || self.busy || self.transcribing {
            return;
        }
        self.error.clear();
        let stop = Arc::new(AtomicBool::new(false));
        self.recording = Some(stop.clone());
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = background(move || audio::record(stop)).await;
            this.update_in(cx, |this, window, cx| {
                this.recording = None;
                match result {
                    Ok(bytes) => this.transcribe("dictado.wav".into(), Ok(bytes), window, cx),
                    Err(error) => this.error = error,
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Asks where to save, then fetches or writes the bytes off the UI thread.
    pub(crate) fn save_as(
        &mut self,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
        bytes: impl FnOnce(Api) -> Result<Vec<u8>, String> + Send + 'static,
    ) {
        let receiver = cx.prompt_for_new_path(&downloads(), Some(name));
        let api = self.api.clone();
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(target))) = receiver.await else { return };
            let result = background(move || {
                std::fs::write(&target, bytes(api)?).map_err(|e| format!("The file could not be saved: {e}"))
            })
            .await;
            if let Err(error) = result {
                this.update(cx, |this, cx| {
                    this.error = error;
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    fn play(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bytes) = self.sounds.get(&key).cloned() else { return };
        if let Err(error) = self.speaker.play(key, bytes) {
            self.error = error;
            return;
        }
        // Redraw when playback ends so the Stop button turns back into Play.
        cx.spawn_in(window, async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(300)).await;
            let Ok(playing) = this.update(cx, |this, _| this.speaker.playing().is_some()) else { break };
            if !playing {
                this.update(cx, |_, cx| cx.notify()).ok();
                break;
            }
        })
        .detach();
    }

    fn toggle_sound(&mut self, key: String, path: String, method: Method, window: &mut Window, cx: &mut Context<Self>) {
        if self.speaker.playing() == Some(key.as_str()) {
            self.speaker.stop();
            return;
        }
        if self.sounds.contains_key(&key) {
            return self.play(key, window, cx);
        }
        self.preparing_voice.insert(key.clone());
        let language = self.config["language"].clone();
        let request = (path.clone(), method.clone());
        self.run(window, cx, move |api| api.bytes(method, &path), move |this, result, window, cx| {
            this.preparing_voice.remove(&key);
            let Some(bytes) = this.fail(result) else { return };
            // The language changed while this recording was made: its voice may be the old one, so ask again.
            if key.starts_with("voice-") && this.config["language"] != language {
                let (path, method) = request;
                return this.toggle_sound(key, path, method, window, cx);
            }
            this.sounds.insert(key.clone(), bytes);
            this.play(key, window, cx);
        });
    }
}

async fn follow(
    this: &WeakEntity<MacBot>,
    cx: &mut AsyncWindowContext,
    api: &Api,
    run: &str,
    retry: Option<&str>,
) -> Result<(), String> {
    let mut events = api.stream(format!("/runs/{run}/events"));
    while let Some(event) = events.next().await {
        let event = event?;
        this.update_in(cx, |this, window, cx| this.on_event(run, &event, retry, window, cx))
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

async fn reload(this: &WeakEntity<MacBot>, cx: &mut AsyncWindowContext, api: &Api, chat: &str) -> Result<(), String> {
    let request = api.clone();
    let path = format!("/chats/{chat}");
    let (conversation, chats) = background(move || Ok((request.get(&path)?, request.get("/chats")?))).await?;
    this.update_in(cx, |this, window, cx| {
        let messages = serde_json::from_value(conversation["messages"].clone()).unwrap_or_default();
        this.set_messages(messages, window, cx);
        this.draft.clear();
        this.chats = serde_json::from_value(chats).unwrap_or_default();
        this.follow_bottom();
        cx.notify();
    })
    .map_err(|e| e.to_string())
}

impl MacBot {
    fn render_sidebar(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().colors;
        let query = self.search.read(cx).value().to_lowercase();
        let matches: Vec<Chat> = self
            .chats
            .iter()
            .filter(|chat| chat.title.to_lowercase().contains(&query))
            .cloned()
            .collect();
        let status = if self.connecting {
            "Starting MacBot…"
        } else if self.connected {
            "Your space stays local"
        } else {
            "Workspace disconnected"
        };
        v_flex()
            .w(px(268.))
            .h_full()
            .flex_none()
            .p_3()
            .gap_2()
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.sidebar_border)
            .child(
                h_flex()
                    .id("brand")
                    .gap_2()
                    .px_2()
                    .py_2()
                    .cursor_pointer()
                    .child(mark(22., theme.primary))
                    .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child("macbot"))
                    .on_click(cx.listener(|this, _, window, cx| this.new_chat(window, cx))),
            )
            .child(
                Button::new("new-chat")
                    .icon(IconName::Plus)
                    .label("New conversation")
                    .tooltip("New conversation (Ctrl+Shift+O)")
                    .outline()
                    .disabled(self.busy)
                    .on_click(cx.listener(|this, _, window, cx| this.new_chat(window, cx))),
            )
            .child(Input::new(&self.search).prefix(Icon::new(IconName::Search).small()).cleanable(true))
            .child(div().pt_2().px_2().text_xs().text_color(theme.muted_foreground).child("Conversations"))
            .child(
                v_flex()
                    .id("history")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .gap_0p5()
                    .children(matches.into_iter().map(|chat| {
                        let selected = self.active.as_deref() == Some(&chat.id);
                        let id = chat.id.clone();
                        Button::new(SharedString::from(format!("chat-{}", chat.id)))
                            .ghost()
                            .w_full()
                            .accessibility_label(chat.title.clone())
                            .selected(selected)
                            .disabled(self.busy)
                            .child(
                                h_flex()
                                    .w_full()
                                    .gap_2()
                                    .child(Icon::new(Lucide::MessageCircle).small().text_color(theme.muted_foreground))
                                    .child(div().flex_1().min_w_0().truncate().child(chat.title.clone())),
                            )
                            .on_click(cx.listener(move |this, _, window, cx| this.select_chat(id.clone(), window, cx)))
                    }))
                    .when(self.chats.is_empty(), |list| {
                        list.child(div().p_2().text_sm().text_color(theme.muted_foreground).child("Your conversations will live here."))
                    })
                    .when(!self.chats.is_empty() && !self.chats.iter().any(|c| c.title.to_lowercase().contains(&query)), |list| {
                        list.child(div().p_2().text_sm().text_color(theme.muted_foreground).child("No matches."))
                    }),
            )
            .child(
                v_flex()
                    .gap_2()
                    .pt_2()
                    .border_t_1()
                    .border_color(theme.sidebar_border)
                    .child(
                        h_flex()
                            .gap_2()
                            .px_2()
                            .child(div().size_2().rounded_full().bg(if self.connected { theme.success } else { theme.muted_foreground }))
                            .child(
                                v_flex()
                                    .child(div().text_sm().child(status))
                                    .child(div().text_xs().text_color(theme.muted_foreground).child("Files and history on your device")),
                            ),
                    )
                    .child(
                        Button::new("settings")
                            .ghost()
                            .icon(IconName::Settings2)
                            .label("Settings")
                            .tooltip("Settings (Ctrl+,)")
                            .justify_start()
                            .on_click(cx.listener(|this, _, window, cx| this.open_settings(window, cx))),
                    ),
            )
    }

    fn render_sources(&self, key: String, sources: &[Source], cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().colors;
        let read = sources.iter().filter(|s| s.status == "read").count();
        let open = self.open_sources.contains(&key);
        let toggle = key.clone();
        v_flex()
            .items_start()
            .gap_1()
            .child(
                Button::new(SharedString::from(format!("sources-{key}")))
                    .ghost()
                    .xsmall()
                    .icon(IconName::Globe)
                    .label(format!("{read} {} · {} found", if read == 1 { "source read" } else { "sources read" }, sources.len()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.open_sources.remove(&toggle) {
                            this.open_sources.insert(toggle.clone());
                        }
                        cx.notify();
                    })),
            )
            .when(open, |list| {
                list.children(sources.iter().enumerate().map(|(index, source)| {
                    let host = if source.kind.as_deref() == Some("document") {
                        "Local attachment".to_string()
                    } else {
                        source.url.trim_start_matches("https://").trim_start_matches("http://").split('/').next().unwrap_or_default().to_string()
                    };
                    let state = match source.status.as_str() {
                        "read" => "Read",
                        "pending" => "Pending",
                        _ => "Unavailable",
                    };
                    let number = source.tag.clone().unwrap_or_else(|| source.id.to_string());
                    let source = source.clone();
                    Button::new(SharedString::from(format!("source-{key}-{index}")))
                        .ghost()
                        .h(px(44.))
                        .accessibility_label(format!("{}, {host}, {state}", source.title))
                        .child(
                            h_flex()
                                .gap_2()
                                .child(div().text_xs().text_color(theme.primary).child(number))
                                .child(
                                    v_flex()
                                        .items_start()
                                        .child(div().text_sm().child(source.title.clone()))
                                        .child(div().text_xs().text_color(theme.muted_foreground).child(format!("{host} · {state}"))),
                                ),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if source.kind.as_deref() == Some("document") {
                                let Some(document) = source.document_id.clone() else { return };
                                let name = source.filename.clone().unwrap_or("document".into());
                                this.save_as(&name, window, cx, move |api| api.bytes(Method::GET, &format!("/uploads/{document}")));
                            } else {
                                open_link(&source.url, cx);
                            }
                        }))
                }))
            })
            .into_any_element()
    }

    fn render_artifact(&self, artifact: &Artifact, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().colors;
        let meta = &artifact.metadata;
        let id = artifact.id.clone();
        let name = artifact.name.clone();
        let mut card = v_flex().gap_2().p_3().rounded_lg().border_1().border_color(theme.border).max_w(px(540.));
        if artifact.kind == "image" {
            if let Some(image) = self.images.get(&artifact.id) {
                let (width, height) = (meta["width"].as_f64().unwrap_or(512.), meta["height"].as_f64().unwrap_or(512.));
                let shown = width.min(512.);
                card = card.child(img(image.clone()).w(px(shown as f32)).h(px((shown * height / width.max(1.)) as f32)).rounded_md());
            }
            if meta["width"].is_number() {
                card = card.child(div().text_xs().text_color(theme.muted_foreground).child(format!(
                    "{} × {} · {}{}",
                    meta["width"],
                    meta["height"],
                    meta["format"].as_str().unwrap_or_default().to_uppercase(),
                    if meta["upscaled"] == true { " · Resized export" } else { "" }
                )));
            }
        }
        let mut actions = h_flex().gap_2();
        if artifact.kind == "audio" {
            let key = format!("artifact-{id}");
            let playing = self.speaker.playing() == Some(key.as_str());
            let path = format!("/artifacts/{id}");
            actions = actions.child(
                Button::new(SharedString::from(format!("play-{id}")))
                    .small()
                    .icon(if playing { IconName::Square } else { IconName::Play })
                    .label(if playing { "Stop" } else { "Play" })
                    .loading(self.preparing_voice.contains(&key))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.toggle_sound(key.clone(), path.clone(), Method::GET, window, cx);
                        cx.notify();
                    })),
            );
        }
        actions = actions.child(
            Button::new(SharedString::from(format!("save-{id}")))
                .small()
                .outline()
                .icon(Icon::new(Lucide::Download))
                .label(name.clone())
                .on_click(cx.listener(move |this, _, window, cx| {
                    let path = format!("/artifacts/{id}");
                    this.save_as(&name, window, cx, move |api| api.bytes(Method::GET, &path));
                })),
        );
        card.child(actions).into_any_element()
    }

    fn render_message(&self, message: &Message, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().colors;
        let body = TextView::markdown(
            SharedString::from(format!("message-{}", message.id)),
            message.content.replace("![", "["),
        )
        .selectable(true)
        .on_link_click(|url, _, _, cx| open_link(url, cx));
        if message.role != "assistant" {
            return h_flex()
                .w_full()
                .justify_end()
                .child(div().max_w(px(620.)).px_4().py_2().rounded_xl().bg(theme.muted).child(body))
                .into_any_element();
        }
        let id = message.id.clone();
        let voice = format!("voice-{id}");
        let has_voice = self.sounds.contains_key(&voice);
        let playing = self.speaker.playing() == Some(voice.as_str());
        let voice_ready = self.ready("read_aloud");
        let mut column = v_flex()
            .flex_1()
            .min_w_0()
            .gap_2()
            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(theme.muted_foreground).child("MacBot"))
            .child(body);
        if !message.sources.is_empty() {
            column = column.child(self.render_sources(message.id.clone(), &message.sources, cx));
        }
        let mut actions = h_flex()
            .gap_1()
            .items_center()
            .child(Icon::new(Lucide::Download).small().text_color(theme.muted_foreground))
            .child(div().text_xs().text_color(theme.muted_foreground).child("Save as"));
        for (format, label) in [("md", "MD"), ("pdf", "PDF"), ("docx", "Word")] {
            let id = id.clone();
            actions = actions.child(
                Button::new(SharedString::from(format!("export-{format}-{id}")))
                    .ghost()
                    .xsmall()
                    .label(label)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let path = format!("/messages/{id}/export/{format}");
                        this.save_as(&format!("MacBot.{format}"), window, cx, move |api| api.bytes(Method::POST, &path));
                    })),
            );
        }
        let speak_key = voice.clone();
        let speak_path = format!("/messages/{id}/speak");
        actions = actions.child(
            Button::new(SharedString::from(format!("speak-{id}")))
                .ghost()
                .xsmall()
                .icon(Icon::new(if playing { Lucide::Square } else { Lucide::Volume2 }))
                .label(if !voice_ready {
                    "Voice preparing"
                } else if self.preparing_voice.contains(&voice) {
                    "Preparing voice…"
                } else if playing {
                    "Stop"
                } else {
                    "Read aloud"
                })
                .disabled(!voice_ready || self.preparing_voice.contains(&voice))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.toggle_sound(speak_key.clone(), speak_path.clone(), Method::POST, window, cx);
                    cx.notify();
                })),
        );
        if has_voice {
            let key = voice.clone();
            actions = actions.child(
                Button::new(SharedString::from(format!("save-voice-{id}")))
                    .ghost()
                    .xsmall()
                    .label("Save audio")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let bytes = this.sounds.get(&key).cloned().unwrap_or_default();
                        this.save_as("MacBot-voice.wav", window, cx, move |_| Ok(bytes));
                    })),
            );
        }
        column = column.child(actions);
        for artifact in &message.artifacts {
            column = column.child(self.render_artifact(artifact, cx));
        }
        h_flex()
            .items_start()
            .gap_3()
            .child(div().pt_1().child(mark(22., theme.primary)))
            .child(column)
            .into_any_element()
    }

    fn render_welcome(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().colors;
        let card = |id: &'static str, icon: Lucide, title: &'static str, detail: &'static str, enabled: bool| {
            Button::new(id)
                .outline()
                .flex_1()
                .h(px(84.))
                .accessibility_label(format!("{title}. {detail}"))
                .disabled(!enabled)
                .child(
                    h_flex()
                        .w_full()
                        .gap_3()
                        .px_2()
                        .child(Icon::new(icon).text_color(theme.primary))
                        .child(
                            v_flex()
                                .items_start()
                                .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                                .child(div().text_sm().text_color(theme.muted_foreground).child(detail)),
                        ),
                )
        };
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_4()
            .px_8()
            .child(mark(64., theme.primary))
            .child(div().text_3xl().font_weight(FontWeight::SEMIBOLD).child("What's on your mind?"))
            .child(
                div()
                    .text_center()
                    .text_color(theme.muted_foreground)
                    .child("A thought, a file, a bigger question. Let's give it shape."),
            )
            .child(
                h_flex()
                    .w_full()
                    .max_w(px(760.))
                    .gap_3()
                    .pt_4()
                    .child(card("go-further", Lucide::Compass, "Go a little further", "Follow a question deeper", self.ready("research")).on_click(
                        cx.listener(|this, _, window, cx| {
                            if this.ready("research") {
                                this.set_mode("research", window, cx);
                                this.set_prompt("Research ", window, cx);
                            }
                        }),
                    ))
                    .child(card("connect-pieces", Lucide::FileText, "Connect the pieces", "Explore your files", self.ready("attachments")).on_click(
                        cx.listener(|this, _, window, cx| {
                            if this.ready("attachments") {
                                this.pick_files(window, cx);
                            }
                        }),
                    ))
                    .child(card("find-rhythm", Lucide::AudioLines, "Find your rhythm", "Give an idea some shape", true).on_click(cx.listener(
                        |this, _, window, cx| {
                            this.set_mode("chat", window, cx);
                            this.set_prompt("Help me develop this idea: ", window, cx);
                        },
                    ))),
            )
    }

    fn render_notices(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().colors;
        let has_conversation = !self.messages.is_empty() || self.busy;
        let mut notices = v_flex().gap_2();
        if let Some((run, proposal)) = self.approval.clone() {
            let decline = run.clone();
            notices = notices.child(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded_lg()
                    .border_1()
                    .border_color(theme.primary)
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(format!(
                        "{} / {}",
                        proposal["server_name"].as_str().unwrap_or_default(),
                        proposal["tool"].as_str().unwrap_or_default()
                    )))
                    .child(div().text_sm().child("MacBot will send these arguments to your connected tool."))
                    .child(
                        div()
                            .p_2()
                            .rounded_md()
                            .bg(theme.muted)
                            .text_xs()
                            .font_family("Consolas")
                            .child(serde_json::to_string_pretty(&proposal["arguments"]).unwrap_or_default()),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(Button::new("approve").primary().label("Approve this call").disabled(self.busy).on_click(cx.listener(
                                move |this, _, window, cx| this.continue_task(run.clone(), Some(true), window, cx),
                            )))
                            .child(Button::new("decline").outline().label("Decline").disabled(self.busy).on_click(cx.listener(
                                move |this, _, window, cx| this.continue_task(decline.clone(), Some(false), window, cx),
                            ))),
                    ),
            );
        }
        if let Some(run) = self.recoverable.clone() {
            notices = notices.child(
                h_flex()
                    .justify_between()
                    .p_3()
                    .rounded_lg()
                    .bg(theme.muted)
                    .child(div().text_sm().child("This task can continue from its saved progress."))
                    .child(Button::new("resume").small().label("Resume task").disabled(self.busy).on_click(cx.listener(
                        move |this, _, window, cx| this.continue_task(run.clone(), None, window, cx),
                    ))),
            );
        }
        if !self.error.is_empty() {
            notices = notices.child(
                h_flex()
                    .justify_between()
                    .gap_2()
                    .p_3()
                    .rounded_lg()
                    .bg(theme.danger.opacity(0.12))
                    .text_color(theme.danger)
                    .child(div().text_sm().child(self.error.clone()))
                    .child(Button::new("dismiss").ghost().xsmall().icon(IconName::Close).tooltip("Dismiss error").on_click(
                        cx.listener(|this, _, _, cx| {
                            this.error.clear();
                            cx.notify();
                        }),
                    )),
            );
        }
        // Chat opens before the other models finish, so their downloads stay visible and pausable here.
        let (preparation, completed, total, reason) = self.setup_state();
        let reason = if self.setup_error.is_empty() { reason } else { self.setup_error.clone() };
        let active = ["downloading", "verifying", "installing"].contains(&preparation.as_str());
        // "waiting" is normal until the automatic start lands; it only needs a notice when that start failed.
        let start_failed = preparation == "waiting" && !self.setup_error.is_empty();
        if active || start_failed || ["failed", "paused"].contains(&preparation.as_str()) {
            let text = match preparation.as_str() {
                "paused" => "Downloads are paused. Some features stay unavailable until you resume.".to_string(),
                "failed" | "waiting" if !reason.is_empty() => format!("Some features couldn't finish preparing: {reason}"),
                "failed" | "waiting" => "Some features haven't finished preparing.".to_string(),
                _ => format!("Preparing the other features · {:.0}%", if total > 0. { (completed / total * 100.).clamp(0., 100.) } else { 0. }),
            };
            let label = match preparation.as_str() {
                "paused" => "Resume",
                "failed" | "waiting" => "Retry",
                _ => "Pause",
            };
            notices = notices.child(
                h_flex()
                    .justify_between()
                    .gap_2()
                    .p_3()
                    .rounded_lg()
                    .bg(theme.muted)
                    .child(div().text_sm().child(text))
                    .child(
                        Button::new("setup-action")
                            .small()
                            .label(label)
                            .loading(self.setup_pending)
                            .disabled(self.setup_pending)
                            .on_click(cx.listener(|this, _, window, cx| this.toggle_download(window, cx))),
                    ),
            );
        }
        let preparation_done = preparation == "ready";
        if !has_conversation && self.connected && !self.model_installed() && preparation_done {
            notices = notices.child(
                h_flex()
                    .justify_between()
                    .p_3()
                    .rounded_lg()
                    .bg(theme.muted)
                    .child(div().text_sm().child(if self.models["available"] == true {
                        "Choose a local model to get started."
                    } else {
                        "Connect a local model to start chatting."
                    }))
                    .child(Button::new("setup-note").small().label("Set up").on_click(cx.listener(|this, _, window, cx| this.open_settings(window, cx)))),
            );
        }
        notices
    }

    fn render_composer(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().colors;
        let recording = self.recording.is_some();
        let dictation = self.ready("dictation");
        let can_send = self.can_send(cx);
        let status = if self.uploading {
            "Reading file…"
        } else if self.transcribing {
            "Transcribing…"
        } else if recording {
            "Recording"
        } else {
            ""
        };
        v_flex()
            .gap_2()
            .p_3()
            .rounded_2xl()
            .border_1()
            .border_color(if recording { theme.danger } else { theme.border })
            .bg(theme.muted)
            .when(!self.uploads.is_empty(), |composer| {
                composer.child(h_flex().flex_wrap().gap_2().children(self.uploads.iter().map(|upload| {
                    let id = upload.id.clone();
                    h_flex()
                        .gap_1()
                        .pl_2()
                        .rounded_md()
                        .border_1()
                        .border_color(theme.border)
                        .child(Icon::new(IconName::FileText).small())
                        .child(div().text_sm().child(upload.name.clone()))
                        .child(
                            Button::new(SharedString::from(format!("remove-{}", upload.id)))
                                .ghost()
                                .xsmall()
                                .icon(IconName::Close)
                                .tooltip(format!("Remove {}", upload.name))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.uploads.retain(|item| item.id != id);
                                    cx.notify();
                                })),
                        )
                })))
            })
            .child(Textarea::new(&self.composer).appearance(false).disabled(self.busy))
            .child(
                h_flex()
                    .justify_between()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().w(px(200.)).child(Select::new(&self.mode_select).small().disabled(self.busy)))
                            .child(
                                Button::new("attach")
                                    .ghost()
                                    .icon(IconName::Plus)
                                    .tooltip(if self.ready("attachments") { "Attach files" } else { "File analysis is preparing" })
                                    .disabled(self.busy || self.uploading || !self.ready("attachments"))
                                    .on_click(cx.listener(|this, _, window, cx| this.pick_files(window, cx))),
                            )
                            .child(div().text_sm().text_color(theme.muted_foreground).child(status)),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .child(
                                Button::new("transcribe-file")
                                    .ghost()
                                    .icon(Icon::new(Lucide::AudioLines))
                                    .tooltip(if dictation { "Transcribe an audio file" } else { "Speech recognition is preparing" })
                                    .disabled(self.busy || self.transcribing || recording || !dictation)
                                    .on_click(cx.listener(|this, _, window, cx| this.pick_audio(window, cx))),
                            )
                            .child(
                                Button::new("mic")
                                    .ghost()
                                    .icon(if recording { IconName::Square } else { IconName::Mic })
                                    .tooltip(if !dictation {
                                        "Speech recognition is preparing"
                                    } else if recording {
                                        "Finish dictation"
                                    } else {
                                        "Dictate a message (up to two minutes)"
                                    })
                                    .disabled(self.busy || self.transcribing || !dictation)
                                    .on_click(cx.listener(|this, _, window, cx| this.toggle_recording(window, cx))),
                            )
                            .child(
                                Button::new("send")
                                    .primary()
                                    .icon(if self.busy { IconName::Square } else { IconName::ArrowUp })
                                    .tooltip(if self.busy { "Stop response" } else { "Send message" })
                                    .disabled(!self.busy && !can_send)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        if this.busy {
                                            this.stop(window, cx)
                                        } else {
                                            this.send(window, cx)
                                        }
                                    })),
                            ),
                    ),
            )
    }

    fn render_workspace(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().colors;
        let has_conversation = !self.messages.is_empty() || self.busy;
        let title = self
            .active
            .as_ref()
            .and_then(|id| self.chats.iter().find(|chat| &chat.id == id))
            .map(|chat| chat.title.clone())
            .unwrap_or("New conversation".into());
        let reasoning = match self.config["reasoning"].as_str() {
            Some("low") => "Low",
            Some("high") => "High",
            _ => "Medium",
        };
        let conversation = if has_conversation {
            let mut list = v_flex().w_full().max_w(px(820.)).mx_auto().gap_6().py_6().px_6();
            for message in self.messages.clone() {
                list = list.child(self.render_message(&message, cx));
            }
            if self.busy {
                let mut column = v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(theme.muted_foreground).child("MacBot"))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().size_2().rounded_full().bg(theme.primary))
                            .child(div().text_sm().text_color(theme.muted_foreground).child(self.stage.clone())),
                    );
                if !self.draft.is_empty() {
                    column = column.child(
                        TextView::markdown("draft", self.draft.replace("![", "["))
                            .on_link_click(|url, _, _, cx| open_link(url, cx)),
                    );
                }
                if !self.sources.is_empty() {
                    let sources = self.sources.clone();
                    column = column.child(self.render_sources("draft".into(), &sources, cx));
                }
                list = list.child(h_flex().items_start().gap_3().child(div().pt_1().child(mark(22., theme.primary))).child(column));
            }
            div()
                .id("conversation")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .child(list)
                .into_any_element()
        } else {
            div().flex_1().min_h_0().child(self.render_welcome(cx)).into_any_element()
        };
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(
                h_flex()
                    .justify_between()
                    .px_5()
                    .py_3()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(div().font_weight(FontWeight::SEMIBOLD).truncate().child(title))
                    .child(
                        Button::new("model-pill")
                            .ghost()
                            .small()
                            .label(format!("MacBot 4B · {reasoning} thinking"))
                            .icon(IconName::ChevronDown)
                            .tooltip(if self.model_installed() { "Ready. Model and thinking settings" } else { "Not ready. Model and thinking settings" })
                            .on_click(cx.listener(|this, _, window, cx| this.open_settings(window, cx))),
                    ),
            )
            .child(conversation)
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(820.))
                    .mx_auto()
                    .px_6()
                    .pb_4()
                    .gap_2()
                    .child(self.render_notices(cx))
                    .child(self.render_composer(cx))
                    .child(
                        h_flex()
                            .justify_between()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(if self.mode == "research" {
                                "Research searches the web and cites its sources."
                            } else {
                                "Runs on this PC. Your files stay here."
                            })
                            .child("MacBot can be wrong. Check what matters."),
                    ),
            )
    }
}

impl Render for MacBot {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().colors;
        let root = div()
            .id("macbot")
            .key_context("MacBot")
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .bg(theme.background)
            .text_color(theme.foreground)
            .on_action(cx.listener(|this, _: &OpenSettings, window, cx| {
                if this.workspace_ready {
                    this.open_settings(window, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &NewConversation, window, cx| {
                if this.workspace_ready && !this.settings.open {
                    this.new_chat(window, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &CloseSettings, _, cx| {
                this.settings.open = false;
                cx.notify();
            }));
        if !self.workspace_ready {
            return root.child(self.render_setup(cx)).into_any_element();
        }
        root.on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| this.attach(paths.paths().to_vec(), window, cx)))
            .child(h_flex().size_full().child(self.render_sidebar(cx)).child(self.render_workspace(cx)))
            .when(self.settings.open, |root| root.child(self.render_settings(window, cx)))
            .into_any_element()
    }
}
