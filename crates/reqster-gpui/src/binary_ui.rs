//! Binary responses: pictures are shown as they are, and any other file
//! can be opened with the app the system uses for it.

use crate::toast::Toast as _;
use std::sync::Arc;

use gpui_kit::component::{ActiveTheme as _, Sizable as _, button::ButtonVariants as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use gpui_kit::assets::IconName as Lucide;
use reqster_core::binary;
use reqster_core::t;

use crate::app::*;
use crate::palette::TextScale as _;

fn image_format(kind: &str) -> Option<ImageFormat> {
    Some(match kind {
        "png" => ImageFormat::Png,
        "jpeg" => ImageFormat::Jpeg,
        "gif" => ImageFormat::Gif,
        "webp" => ImageFormat::Webp,
        "bmp" => ImageFormat::Bmp,
        "ico" => ImageFormat::Ico,
        "tiff" => ImageFormat::Tiff,
        "svg" => ImageFormat::Svg,
        _ => return None,
    })
}

impl Reqster {
    /// Picture of the current response, decoded once per response.
    fn response_image(&mut self) -> Option<Arc<Image>> {
        if let Some(img) = &self.resp_image {
            return Some(img.clone());
        }
        let Some(RespState::Ok(r)) = &self.tab().response else { return None };
        let format = binary::image_kind(r.content_type(), &r.body).and_then(image_format)?;
        let img = Arc::new(Image::from_bytes(format, r.body.clone()));
        self.resp_image = Some(img.clone());
        Some(img)
    }

    /// Writes the body to a temporary file and opens it with the app
    /// the system uses for that kind of file.
    pub fn open_response_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(RespState::Ok(r)) = &self.tab().response else { return };
        let url = if r.final_url.is_empty() { &r.sent.url } else { &r.final_url };
        let ext = binary::extension(r.content_type(), url, &r.body);
        let path = std::env::temp_dir().join(format!("reqster-response-{}.{ext}", uuid::Uuid::new_v4()));
        match std::fs::write(&path, &r.body) {
            Ok(()) => {
                let p = path.to_string_lossy().replace('\\', "/");
                cx.open_url(&format!("file:///{}", p.trim_start_matches('/')));
            }
            Err(e) => window.toast(t!("The file could not be opened: {error}", error = e.to_string()), cx),
        }
    }

    /// File name offered when saving the response.
    pub fn response_file_name(&self) -> String {
        match &self.tab().response {
            Some(RespState::Ok(r)) => {
                let url = if r.final_url.is_empty() { &r.sent.url } else { &r.final_url };
                let ext = binary::extension(r.content_type(), url, &r.body);
                let ext = if ext == "bin" && !r.is_binary() {
                    match r.syntax() {
                        "json" => "json",
                        "html" if r.is_html() => "html",
                        "html" => "xml",
                        "javascript" => "js",
                        "css" => "css",
                        "yaml" => "yaml",
                        _ => "txt",
                    }
                    .to_string()
                } else {
                    ext
                };
                format!("response.{ext}")
            }
            _ => "response".into(),
        }
    }

    /// Body of a binary response: the picture, or what the file is with
    /// a way to open it.
    pub fn render_binary_body(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let image = self.response_image();
        let Some(RespState::Ok(r)) = &self.tab().response else { return div().into_any_element() };
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let url = if r.final_url.is_empty() { &r.sent.url } else { &r.final_url };
        let ext = binary::extension(r.content_type(), url, &r.body);
        let size = crate::ui::human_size(r.body.len());
        let kind = if ext == "bin" { t!("Binary file").to_string() } else { ext.to_ascii_uppercase() };
        let caption = format!("{kind} · {size}");

        if let Some(image) = image {
            return v_flex()
                .size_full()
                .p_3()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .rounded_md()
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.muted.opacity(0.5))
                        .relative()
                        // The box is measured first; the picture then gets its size in
                        // pixels and shrinks to fit it, never growing past its own size.
                        .child({
                            let view = cx.entity().downgrade();
                            canvas(
                                move |bounds, _, cx| {
                                    view.update(cx, |this, cx| {
                                        if this.resp_image_box != Some(bounds.size) {
                                            this.resp_image_box = Some(bounds.size);
                                            cx.notify();
                                        }
                                    })
                                    .ok();
                                },
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .top_3()
                            .left_3()
                            .right_3()
                            .bottom_3()
                        })
                        .when_some(self.resp_image_box, |el, size| {
                            el.child(
                                img(image)
                                    .absolute()
                                    .top_3()
                                    .left_3()
                                    .w(size.width)
                                    .h(size.height)
                                    .object_fit(ObjectFit::ScaleDown)
                                    .with_fallback(move || {
                                        div()
                                            .size_full()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_color(muted)
                                            .child(t!("The picture could not be read."))
                                            .into_any_element()
                                    }),
                            )
                        }),
                )
                .child(div().text_meta().text_color(muted).child(caption))
                .into_any_element();
        }

        let icon = match ext.as_str() {
            "pdf" | "doc" | "docx" => Lucide::FileText,
            "zip" | "gz" | "tar" | "7z" => Lucide::FileArchive,
            "mp3" | "ogg" | "wav" => Lucide::FileMusic,
            "mp4" | "webm" => Lucide::FilePlay,
            "xls" | "xlsx" => Lucide::FileSpreadsheet,
            _ => Lucide::File,
        };
        crate::ui::empty_state(icon, t!("Binary response"), caption, None, cx)
            .child(
                h_flex()
                    .gap_2()
                    .pt_1()
                    .child(
                        crate::ui::btn("bin-open")
                            .icon(Lucide::ExternalLink)
                            .label(t!("Open"))
                            .small()
                            .primary()
                            .tooltip(t!("Open it with the system app"))
                            .on_click(cx.listener(|this, _, w, cx| this.open_response_file(w, cx))),
                    )
                    .child(
                        crate::ui::btn("bin-hex")
                            .icon(Lucide::Binary)
                            .label(t!("Show as hex"))
                            .small()
                            .outline()
                            .on_click(cx.listener(|this, _, w, cx| this.set_response_view(4, w, cx))),
                    ),
            )
            .into_any_element()
    }
}
