//! First-run screen: engine preparation, then the essential model downloads.
use crate::app::{mark, MacBot, ESSENTIAL_MODELS};
use gpui_kit::component::{button::{Button, ButtonVariants}, v_flex, h_flex, ActiveTheme, Disableable, IconName};
use gpui_kit::{prelude::FluentBuilder, *};
use reqwest::Method;

fn size(value: f64) -> String {
    if value < 1024f64.powi(3) {
        format!("{:.1} MB", value / 1024f64.powi(2))
    } else {
        format!("{:.2} GB", value / 1024f64.powi(3))
    }
}

impl MacBot {
    pub(crate) fn setup_state(&self) -> (String, f64, f64, String) {
        if self.engines.status == "ready" {
            let p = &self.preparation;
            (
                p["status"].as_str().unwrap_or_default().to_string(),
                p["completed"].as_f64().unwrap_or_default(),
                p["total"].as_f64().unwrap_or_default(),
                p["error"].as_str().unwrap_or_default().to_string(),
            )
        } else {
            let e = &self.engines;
            (e.status.clone(), e.completed as f64, e.total as f64, e.error.clone())
        }
    }

    pub(crate) fn toggle_download(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (status, ..) = self.setup_state();
        let active = ["downloading", "verifying", "installing"].contains(&status.as_str());
        if self.engines.status != "ready" {
            if active {
                self.runtime.pause();
            } else {
                crate::runtime::begin_startup(&self.runtime);
            }
            return;
        }
        self.setup_pending = true;
        let path = if active { "/setup/pause" } else { "/setup" };
        self.run(window, cx, move |api| api.quick(Method::POST, path), |this, result, _, _| {
            this.setup_pending = false;
            if let Err(error) = result {
                // In the workspace the poll clears setup_error on paused/active states, so use the main error banner.
                if this.workspace_ready {
                    this.error = error;
                } else {
                    this.setup_error = error;
                }
            }
        });
    }

    pub(crate) fn render_setup(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().colors;
        let (status, completed, total, error) = self.setup_state();
        let status = if status.is_empty() { "waiting".to_string() } else { status };
        let failure = if self.setup_error.is_empty() { error } else { self.setup_error.clone() };
        let failed = !failure.is_empty() || status == "failed";
        let active = ["downloading", "verifying", "installing"].contains(&status.as_str());
        let recoverable = ["paused", "failed", "waiting"].contains(&status.as_str());
        let percent = if total > 0. { (completed / total * 100.).clamp(0., 100.) } else { 0. };
        let heading = if status == "paused" { "Paused" } else if failed { "Couldn't finish" } else { "Getting ready" };
        let label = match status.as_str() {
            "paused" => "Progress saved",
            _ if failed => "Download incomplete",
            "downloading" => "Downloading",
            "installing" => "Setting up",
            _ => "Checking files",
        };
        let action = if self.setup_pending {
            if active { "Pausing…" } else { "Resuming…" }
        } else if active {
            "Pause download"
        } else if status == "paused" {
            "Resume download"
        } else if failed {
            "Try again"
        } else {
            "Start downloads"
        };
        let finished = ESSENTIAL_MODELS.iter().filter(|id| self.model_ready(id)).count();
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .child(
                v_flex()
                    .w(px(440.))
                    .gap_5()
                    .p_8()
                    .rounded_2xl()
                    .bg(theme.muted)
                    .border_1()
                    .border_color(theme.border)
                    .child(h_flex().gap_2().child(mark(22., theme.primary)).child(div().font_weight(FontWeight::SEMIBOLD).child("MacBot")))
                    .child(div().text_3xl().font_weight(FontWeight::SEMIBOLD).child(heading))
                    .child(
                        v_flex()
                            .gap_2()
                            .child(
                                h_flex()
                                    .justify_between()
                                    .text_sm()
                                    .child(label)
                                    .child(if total > 0. { format!("{percent:.0}%") } else { String::new() }),
                            )
                            .child(
                                div()
                                    .h(px(6.))
                                    .w_full()
                                    .rounded_full()
                                    .bg(theme.border)
                                    .child(div().h_full().rounded_full().bg(theme.primary).w(relative(percent as f32 / 100.))),
                            )
                            .child(
                                h_flex()
                                    .justify_between()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(if total > 0. { format!("{} / {}", size(completed), size(total)) } else { String::new() })
                                    .child(if self.preparation.is_object() {
                                        format!("{finished} of {} complete", ESSENTIAL_MODELS.len())
                                    } else {
                                        String::new()
                                    }),
                            ),
                    )
                    .when(!failure.is_empty(), |panel| {
                        panel.child(
                            v_flex()
                                .gap_1()
                                .text_sm()
                                .text_color(theme.danger)
                                .child("Check your connection and free space, then try again.")
                                .child(div().text_xs().text_color(theme.muted_foreground).child(failure.clone())),
                        )
                    })
                    .when(active || recoverable || failed, |panel| {
                        panel.child(
                            Button::new("setup-action")
                                .primary()
                                .icon(if active { IconName::Pause } else if status == "paused" { IconName::Play } else { IconName::RotateCw })
                                .label(action)
                                .disabled(self.setup_pending)
                                .on_click(cx.listener(|this, _, window, cx| this.toggle_download(window, cx))),
                        )
                    }),
            )
    }
}
