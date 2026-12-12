//! Documentación de una colección: descripción, vista en el navegador y
//! exportación a HTML o Markdown.

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{
    button::ButtonVariants as _, h_flex, input::Editor, v_flex, ActiveTheme as _, Sizable as _, WindowExt as _,
};
use gpui_kit::*;
use reqster_core::{docs, Item};
use uuid::Uuid;

use crate::app::Reqster;
use crate::ui::{field_label, footer};

type Cx<'a> = Context<'a, Reqster>;

/// Nombre de archivo sin caracteres raros.
fn file_stem(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
        .collect();
    let s = s.trim_matches('-').to_string();
    if s.is_empty() { "coleccion".into() } else { s }
}

impl Reqster {
    /// Guarda la descripción escrita en el diálogo.
    fn save_collection_description(&mut self, cid: Uuid, cx: &mut Cx) {
        let text = self.dlg_md.read(cx).value().to_string();
        if let Some(c) = self.ws.collection_mut(cid) {
            if c.description != text {
                c.description = text;
                self.persist();
            }
        }
    }

    pub fn open_docs_dialog(&mut self, cid: Uuid, window: &mut Window, cx: &mut Cx) {
        let Some(c) = self.ws.collection(cid) else { return };
        let name = c.name.clone();
        let requests = c.requests().len();
        let examples: usize = c.requests().iter().map(|(_, r)| r.examples.len()).sum();
        let described = c.requests().iter().filter(|(_, r)| !r.description.trim().is_empty()).count();
        fn folders(items: &[Item]) -> usize {
            items.iter().map(|i| if let Item::Folder(f) = i { 1 + folders(&f.items) } else { 0 }).sum()
        }
        let n_folders = folders(&c.items);
        let desc = c.description.clone();
        self.dlg_md.update(cx, |s, cx| s.set_value(desc, window, cx));
        let view = cx.entity().downgrade();
        let md = self.dlg_md.clone();
        let plural = |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        let summary = format!(
            "{}, {}, {} con descripción y {}.",
            plural(requests, "petición", "peticiones"),
            plural(n_folders, "carpeta", "carpetas"),
            described,
            plural(examples, "ejemplo de respuesta", "ejemplos de respuesta"),
        );
        window.open_dialog(cx, move |d, _, cx| {
            let theme = cx.theme();
            let muted = theme.muted_foreground;
            let (v1, v2, v3) = (view.clone(), view.clone(), view.clone());
            d.title(format!("Documentación de «{name}»"))
                .w(px(720.))
                .child(
                    v_flex()
                        .gap_3()
                        .child(
                            div().text_xs().text_color(muted).child(
                                "Se arma con la descripción de la colección, de cada carpeta y de cada petición (pestaña Docs), sus parámetros, encabezados, cuerpo y ejemplos. Los secretos no se incluyen.",
                            ),
                        )
                        .child(div().text_sm().child(summary.clone()))
                        .child(field_label("Descripción de la colección (Markdown)", cx))
                        .child(
                            div()
                                .h(px(220.))
                                .rounded(px(8.))
                                .border_1()
                                .border_color(theme.border)
                                .overflow_hidden()
                                .child(Editor::new(&md).h(relative(1.))),
                        )
                        .child(
                            h_flex()
                                .gap_2()
                                .child(
                                    crate::ui::boton("docs-open")
                                        .icon(Lucide::ExternalLink)
                                        .label("Abrir en el navegador")
                                        .small()
                                        .outline()
                                        .on_click(move |_, w, cx| {
                                            let _ = v1.update(cx, |this, cx| this.docs_preview(cid, w, cx));
                                        }),
                                )
                                .child(
                                    crate::ui::boton("docs-html")
                                        .icon(Lucide::Download)
                                        .label("Exportar HTML…")
                                        .small()
                                        .ghost()
                                        .on_click(move |_, w, cx| {
                                            let _ = v2.update(cx, |this, cx| this.docs_export(cid, false, w, cx));
                                        }),
                                )
                                .child(
                                    crate::ui::boton("docs-md")
                                        .icon(Lucide::FileText)
                                        .label("Exportar Markdown…")
                                        .small()
                                        .ghost()
                                        .on_click(move |_, w, cx| {
                                            let _ = v3.update(cx, |this, cx| this.docs_export(cid, true, w, cx));
                                        }),
                                ),
                        ),
                )
                .footer(footer(&view, "Guardar", move |this, _, cx| {
                    this.save_collection_description(cid, cx);
                    true
                }))
        });
    }

    /// Escribe la página en la carpeta de datos y la abre en el navegador.
    fn docs_preview(&mut self, cid: Uuid, window: &mut Window, cx: &mut Cx) {
        self.save_collection_description(cid, cx);
        let Some(c) = self.ws.collection(cid) else { return };
        let dir = reqster_core::store::data_dir().join("docs");
        let path = dir.join(format!("{}.html", file_stem(&c.name)));
        let res = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&path, docs::collection_html(c)));
        match res {
            Ok(_) => {
                let p = path.display().to_string().replace('\\', "/");
                cx.open_url(&format!("file:///{}", p.trim_start_matches('/')))
            }
            Err(e) => window.push_notification(format!("No se pudo crear la página: {e}"), cx),
        }
    }

    fn docs_export(&mut self, cid: Uuid, markdown: bool, window: &mut Window, cx: &mut Cx) {
        self.save_collection_description(cid, cx);
        let Some(c) = self.ws.collection(cid) else { return };
        let (text, ext) = if markdown { (docs::collection_markdown(c), "md") } else { (docs::collection_html(c), "html") };
        let file = format!("{}.{ext}", file_stem(&c.name));
        if let Some(path) = rfd::FileDialog::new().set_file_name(file).save_file() {
            match std::fs::write(&path, text) {
                Ok(_) => window.push_notification(format!("Documentación guardada en {}", path.display()), cx),
                Err(e) => window.push_notification(format!("No se pudo guardar: {e}"), cx),
            }
        }
    }
}
