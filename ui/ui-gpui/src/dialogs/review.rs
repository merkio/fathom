//! "Review changes": the staged edits and deletions, and the one button that applies them.

use client_core::presenter::{Presenter, ReviewKind};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Disableable as _, IconName, Sizable as _, StyledExt as _};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, Entity, FocusHandle, IntoElement, Render, Subscription, TestSupportExt as _,
    Window, div, px,
};

use super::{Built, footer, subtitle, tell};
use crate::model::{Changed, Model};
use crate::theme::palette;
use crate::widgets::{band, muted, said, section_label};

struct Review {
    model: Entity<Model>,
    /// The keyboard starts on Cancel, so that Enter neither applies nor takes a change back.
    cancel: FocusHandle,
    _subscription: Subscription,
}

impl Render for Review {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let Some(tab) = self.model.read(cx).presenter().selected else {
            return div();
        };
        let (lines, summary, applying) = self.model.update(cx, |m, _| {
            let presenter = m.cached();
            let lines = presenter.review_lines(tab);
            let summary = presenter.review_summary(tab);
            let applying = presenter.grid_snapshot(tab).applying;
            (lines, summary, applying)
        });
        let cell = |width: f32| div().w(px(width)).flex_shrink_0();
        let rows = lines.iter().enumerate().map(|(ix, line)| {
            let (kind, color) = match line.kind {
                ReviewKind::Update => ("Update", p.warning),
                ReviewKind::Delete => ("Delete", p.danger),
            };
            let index = line.index;
            let change = match line.kind {
                ReviewKind::Update => {
                    div().children(line.columns.iter().map(|(column, old, new)| {
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .child(div().font_bold().child(column.clone()))
                            .child(
                                div()
                                    .line_through()
                                    .text_color(p.text_muted)
                                    .child(old.clone()),
                            )
                            .child("\u{2192}")
                            .child(div().text_color(p.success).child(new.clone()))
                    }))
                }
                ReviewKind::Delete => div().font_bold().child(line.label.clone()),
            };
            let spoken = match line.kind {
                ReviewKind::Update => format!(
                    "Update row {}: {}",
                    line.row,
                    line.columns
                        .iter()
                        .map(|(c, old, new)| format!("{c} from {old} to {new}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                ReviewKind::Delete => format!("Delete row {}: {}", line.row, line.label),
            };
            div()
                .id(("review-line", ix))
                .role(gpui_kit::Role::ListItem)
                .aria_label(spoken)
                .test_support()
                .flex()
                .items_start()
                .gap_3()
                .py_2()
                .border_b_1()
                .border_color(p.border)
                .child(cell(84.).text_color(color).child(kind))
                .child(
                    cell(96.)
                        .text_color(p.text_muted)
                        .truncate()
                        .child(line.row.clone()),
                )
                .child(div().flex_1().min_w_0().child(change))
                .child(tell(
                    Button::new(("take-back", ix))
                        .ghost()
                        .xsmall()
                        .icon(IconName::Close)
                        .accessibility_label(format!("Take back the change to row {}", line.row))
                        .tooltip("Take this change back"),
                    &self.model,
                    cx,
                    move |p| p.unstage_row(tab, index),
                ))
        });
        let rows: Vec<_> = rows.collect();
        let count = lines.len();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(subtitle(summary.title, cx))
            .child(
                band(p.surface, p.text)
                    .font_semibold()
                    .child(said("review-place", summary.place)),
            )
            .child(
                div()
                    .flex()
                    .gap_3()
                    .child(cell(84.).child(section_label("Operation", cx)))
                    .child(cell(96.).child(section_label("Row", cx)))
                    .child(section_label("Change", cx)),
            )
            .child(
                div()
                    .id("review-lines")
                    .max_h(px(300.))
                    .overflow_y_scroll()
                    .border_t_1()
                    .border_color(p.border)
                    .children(rows),
            )
            .child(
                band(p.warning_soft, p.warning)
                    .when_some(summary.deletions, |d, text| {
                        d.child(said("review-deletions", text).font_bold())
                    })
                    .child(div().text_size(px(12.)).child(summary.note)),
            )
            .child(
                footer()
                    .justify_between()
                    .child(muted("Nothing has been applied yet.", cx).text_size(px(12.)))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .when(applying, |d| d.child(Spinner::new().small()))
                            .child(tell(
                                Button::new("cancel-review")
                                    .track_focus(&self.cancel)
                                    .outline()
                                    .label("Cancel")
                                    .disabled(applying),
                                &self.model,
                                cx,
                                move |p| p.close_review(tab),
                            ))
                            .child(tell(
                                Button::new("apply-changes")
                                    .primary()
                                    .label(summary.apply)
                                    .disabled(applying || count == 0),
                                &self.model,
                                cx,
                                move |p: &mut Presenter| p.apply_staged(tab),
                            )),
                    ),
            )
    }
}

pub(super) fn build(model: Entity<Model>, window: &mut Window, cx: &mut App) -> Built {
    let cancel = cx.focus_handle();
    let focus = cancel.clone();
    window.defer(cx, move |window, cx| focus.focus(window, cx));
    let view = cx.new(|cx| {
        let subscription = cx.subscribe(&model, |_, _, _: &Changed, cx| cx.notify());
        Review {
            model,
            cancel,
            _subscription: subscription,
        }
    });
    Built {
        view: view.into(),
        width: px(760.),
        title: "Review changes".into(),
        confirm: None,
    }
}
