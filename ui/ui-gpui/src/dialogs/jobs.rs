//! The jobs (exports, backups, restores): one row each, and the list of them all.

use client_core::presenter::{ExportJob, HOLDS_SESSION, JobState, Presenter, Tone};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Disableable as _, Sizable as _, StyledExt as _};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, IntoElement, Render, Role, SharedString, Subscription,
    TestSupportExt as _, Window, div, px,
};

use super::{Built, footer};
use crate::forms::telling;
use crate::model::{Changed, Model};
use crate::theme::{self, palette};
use crate::widgets::{muted, said};

/// One job: what it is, where it stands, and Cancel while it runs.
pub(super) fn job_row(ix: usize, job: &ExportJob, model: &Entity<Model>, cx: &App) -> AnyElement {
    let p = palette(cx);
    let title = job.title();
    let (status, tone) = job.status();
    let color = match tone {
        Tone::Muted => p.text_muted,
        Tone::Success => p.success,
        Tone::Danger => p.danger,
    };
    let running = matches!(job.state, JobState::Running | JobState::Cancelling);
    let id = job.id;
    div()
        .id(("job", ix))
        .role(Role::ListItem)
        .aria_label(SharedString::from(format!(
            "{title} to {}: {status}",
            job.destination
        )))
        .test_support()
        .flex()
        .flex_col()
        .gap_0p5()
        .py_1p5()
        .border_b_1()
        .border_color(p.border)
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .when(running, |d| d.child(Spinner::new().small()))
                .child(div().min_w_0().truncate().font_bold().child(title.clone()))
                .child(
                    div()
                        .text_color(p.text_muted)
                        .child(job.destination.clone()),
                )
                .child(div().flex_1())
                .when(job.state.is_active(), |d| {
                    d.child(
                        Button::new(("cancel-job", ix))
                            .outline()
                            .small()
                            .label("Cancel")
                            .accessibility_label(format!("Cancel {title}"))
                            .disabled(job.state == JobState::Cancelling)
                            .on_click(telling(model, move |p| p.cancel_job(id))),
                    )
                }),
        )
        .child(
            div()
                .text_size(px(theme::SMALL))
                .text_color(color)
                .child(status),
        )
        .children(job.note.clone().map(|note| {
            div()
                .text_size(px(theme::SMALL))
                .text_color(p.warning)
                .child(note)
        }))
        .when(job.holds_session && job.state.is_active(), |d| {
            d.child(
                said("job-holds-session", HOLDS_SESSION)
                    .text_size(px(theme::SMALL))
                    .text_color(p.warning),
            )
        })
        .into_any_element()
}

struct Jobs {
    model: Entity<Model>,
    _subscription: Subscription,
}

impl Render for Jobs {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let presenter = self.model.read(cx).presenter();
        // The newest first.
        let rows: Vec<AnyElement> = presenter
            .jobs
            .iter()
            .enumerate()
            .rev()
            .map(|(ix, job)| job_row(ix, job, &self.model, cx))
            .collect();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .when(rows.is_empty(), |d| {
                d.child(muted("Nothing has run yet.", cx))
            })
            .children(rows)
            .child(
                footer()
                    .child(
                        Button::new("clear-jobs")
                            .outline()
                            .small()
                            .label("Clear finished")
                            .on_click(telling(&self.model, Presenter::clear_finished_jobs)),
                    )
                    .child(
                        Button::new("close-jobs")
                            .primary()
                            .small()
                            .label("Close")
                            .on_click(telling(&self.model, |p| p.jobs_open = false)),
                    ),
            )
    }
}

pub(super) fn build(model: Entity<Model>, cx: &mut App) -> Built {
    let view = cx.new(|cx| {
        let subscription = cx.subscribe(&model, |_, _, _: &Changed, cx| cx.notify());
        Jobs {
            model,
            _subscription: subscription,
        }
    });
    Built {
        view: view.into(),
        width: px(600.),
        title: "Jobs".into(),
        confirm: None,
    }
}
