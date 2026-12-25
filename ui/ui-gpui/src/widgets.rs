//! Small pieces the views share.

use std::borrow::Cow;

use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Icon, Sizable as _, StyledExt as _};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, AssetSource, Div, ElementId, Hsla, Role, SharedString, StatefulInteractiveElement,
    TestSupportExt as _, div, px, relative,
};

use crate::theme::palette;

/// A small upper-case muted heading ("EXPLORER", "INSTANCES").
pub(crate) fn section_label(text: &str, cx: &App) -> Div {
    div()
        .text_size(px(11.))
        .font_bold()
        .text_color(palette(cx).text_muted)
        .child(text.to_uppercase())
}

/// A line of muted text.
pub(crate) fn muted<T: Into<SharedString>>(
    text: T,
    cx: &App,
) -> impl StatefulInteractiveElement + ParentElement + Styled + IntoElement + use<T> {
    let text = text.into();
    said(text.clone(), text).text_color(palette(cx).text_muted)
}

/// The second, smaller line under something.
pub(crate) fn note<T: Into<SharedString>>(
    text: T,
    cx: &App,
) -> impl StatefulInteractiveElement + ParentElement + Styled + IntoElement + use<T> {
    muted(text, cx).text_size(px(12.))
}

/// Text that assistive technology and tests can find by its id.
pub(crate) fn said<I: Into<ElementId>, T: Into<SharedString>>(
    id: I,
    text: T,
) -> impl StatefulInteractiveElement + ParentElement + Styled + IntoElement + use<I, T> {
    let text = text.into();
    div()
        .id(id)
        .role(Role::Label)
        .aria_label(text.clone())
        .line_height(relative(1.5))
        .child(text)
        .test_support()
}

/// A spinner with what is being waited for.
pub(crate) fn busy(text: &'static str, cx: &App) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(Spinner::new().small())
        .child(muted(text, cx))
}

/// A coloured band holding a warning or a remark.
pub(crate) fn band(fill: Hsla, text: Hsla) -> Div {
    div()
        .w_full()
        .px_3()
        .py_2()
        .rounded(px(6.))
        .bg(fill)
        .text_color(text)
}

/// A keyboard shortcut beside a label.
pub(crate) fn hint(text: Option<String>, color: Hsla) -> Option<Div> {
    text.map(|t| div().text_size(px(11.)).text_color(color).child(t))
}

gpui_kit::assets::icon_assets!(
    ExtraIcons,
    [
        CodeXml,
        Database,
        Funnel,
        Pencil,
        Save,
        SunMoon,
        Table,
        Trash,
        ArrowUpRight,
        CloudUpload,
        CloudDownload,
        Download
    ]
);

/// The icons the component library draws plus the few Fathom adds.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui_kit::Result<Option<Cow<'static, [u8]>>> {
        match ExtraIcons.load(path)? {
            Some(bytes) => Ok(Some(bytes)),
            None => gpui_kit::assets::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> gpui_kit::Result<Vec<SharedString>> {
        let mut all = gpui_kit::assets::Assets.list(path)?;
        all.extend(ExtraIcons.list(path)?);
        Ok(all)
    }
}

/// An icon by its file name in the catalog.
pub(crate) fn icon(name: &str) -> Icon {
    Icon::empty().path(format!("icons/{name}.svg"))
}
