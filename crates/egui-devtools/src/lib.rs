//! Herramienta de desarrollo reutilizable e independiente para aplicaciones `eframe` / `egui`,
//! con UX estilo Nuxt DevTools / Chrome Elements e interfaz bilingüe (`ES | EN`).
//!
//! Uso mínimo:
//! ```ignore
//! devtools.begin_frame(ctx);
//! devtools.handle_shortcuts(ctx); // F12 / Ctrl+Shift+I
//! egui_devtools::track_rect(ctx, "player_bar", "player_bar", Some("root"), rect, [0.0; 4], [0.0; 4], "");
//! devtools.show(ctx);
//! ```

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use egui::{
    pos2, vec2, Button, Color32, Key, LayerId, Order, Rect, RichText, Rounding, ScrollArea, Sense,
    Stroke, Ui,
};

const MAX_FRAME_SAMPLES: usize = 120;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Lang {
    #[default]
    Es,
    En,
}

impl Lang {
    pub fn code(self) -> &'static str {
        match self {
            Self::Es => "ES",
            Self::En => "EN",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DevToolsTab {
    #[default]
    Inspector,
    Styles,
    Memory,
    Performance,
}

#[derive(Debug, Clone, PartialEq)]
pub struct InspectNode {
    pub id: String,
    pub name: String,
    pub parent: Option<String>,
    pub rect: Rect,
    /// `[left, right, top, bottom]`
    pub padding: [f32; 4],
    /// `[left, right, top, bottom]`
    pub margin: [f32; 4],
    pub meta: String,
}

#[derive(Debug, Default, Clone)]
struct FrameRegistry {
    prev: Vec<InspectNode>,
    curr: Vec<InspectNode>,
}

fn registry_id() -> egui::Id {
    egui::Id::new("egui_devtools_node_registry")
}

/// Registra un nodo de inspección en el frame actual para el selector visual y el árbol.
pub fn track(ctx: &egui::Context, node: InspectNode) {
    ctx.data_mut(|d| {
        let reg = d.get_temp_mut_or_default::<FrameRegistry>(registry_id());
        if let Some(existing) = reg.curr.iter_mut().find(|n| n.id == node.id) {
            *existing = node;
        } else {
            reg.curr.push(node);
        }
    });
}

/// Atajo ergonómico para registrar un rectángulo con padding, margin y metadatos.
#[allow(clippy::too_many_arguments)]
pub fn track_rect(
    ctx: &egui::Context,
    id: &str,
    name: &str,
    parent: Option<&str>,
    rect: Rect,
    padding: [f32; 4],
    margin: [f32; 4],
    meta: &str,
) {
    track(
        ctx,
        InspectNode {
            id: id.to_string(),
            name: name.to_string(),
            parent: parent.map(str::to_string),
            rect,
            padding,
            margin,
            meta: meta.to_string(),
        },
    );
}

#[derive(Debug)]
pub struct DevTools {
    open: bool,
    picking: bool,
    #[cfg(debug_assertions)]
    debug_hover_wireframe: bool,
    lang: Lang,
    active_tab: DevToolsTab,
    selected_id: Option<String>,
    copied_until: Option<Instant>,
    devtools_win_rect: Option<Rect>,
    last_frame: Option<Instant>,
    frame_times_ms: VecDeque<f32>,
}

impl Default for DevTools {
    fn default() -> Self {
        Self::with_lang(Lang::Es)
    }
}

impl DevTools {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_lang(lang: Lang) -> Self {
        Self {
            open: false,
            picking: false,
            #[cfg(debug_assertions)]
            debug_hover_wireframe: false,
            lang,
            active_tab: DevToolsTab::Inspector,
            selected_id: None,
            copied_until: None,
            devtools_win_rect: None,
            last_frame: None,
            frame_times_ms: VecDeque::with_capacity(MAX_FRAME_SAMPLES),
        }
    }

    pub fn lang(&self) -> Lang {
        self.lang
    }

    pub fn set_lang(&mut self, lang: Lang) {
        self.lang = lang;
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn set_open(&mut self, open: bool) {
        self.open = open;
        if !open {
            self.picking = false;
        }
    }

    pub fn toggle(&mut self) {
        self.set_open(!self.open);
    }

    pub fn is_picking(&self) -> bool {
        self.picking
    }

    /// Rota los nodos registrados del frame anterior al actual (llamar al inicio de `update`).
    pub fn begin_frame(&mut self, ctx: &egui::Context) {
        ctx.data_mut(|d| {
            let reg = d.get_temp_mut_or_default::<FrameRegistry>(registry_id());
            reg.prev = std::mem::take(&mut reg.curr);
        });
    }

    /// Registra la duración del frame actual en ms.
    pub fn record_frame_ms(&mut self, ms: f32) {
        if !ms.is_finite() || ms < 0.0 {
            return;
        }
        if self.frame_times_ms.len() >= MAX_FRAME_SAMPLES {
            self.frame_times_ms.pop_front();
        }
        self.frame_times_ms.push_back(ms);
    }

    /// Devuelve `(media_ms, min_ms, max_ms, fps_estimado)`.
    pub fn frame_stats(&self) -> (f32, f32, f32, f32) {
        if self.frame_times_ms.is_empty() {
            return (0.0, 0.0, 0.0, 0.0);
        }
        let mut sum = 0.0_f32;
        let mut min_v = f32::INFINITY;
        let mut max_v = 0.0_f32;
        for &v in &self.frame_times_ms {
            sum += v;
            min_v = min_v.min(v);
            max_v = max_v.max(v);
        }
        let avg = sum / self.frame_times_ms.len() as f32;
        let fps = if avg > 0.001 { 1000.0 / avg } else { 0.0 };
        (avg, min_v, max_v, fps)
    }

    /// Escucha `F12` o `Ctrl+Shift+I` para alternar el panel.
    pub fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        if let Some(prev) = self.last_frame.replace(now) {
            self.record_frame_ms(now.duration_since(prev).as_secs_f32() * 1000.0);
        }

        let toggled = ctx.input(|i| {
            i.key_pressed(Key::F12)
                || (i.modifiers.ctrl && i.modifiers.shift && i.key_pressed(Key::I))
        });
        if toggled {
            self.toggle();
        }
        if ctx.input(|i| i.key_pressed(Key::Escape)) && self.picking {
            self.picking = false;
        }
        #[cfg(debug_assertions)]
        ctx.set_debug_on_hover(self.open && self.debug_hover_wireframe);
    }

    fn snapshot_nodes(&self, ctx: &egui::Context) -> Vec<InspectNode> {
        let mut nodes = ctx.data(|d| {
            d.get_temp::<FrameRegistry>(registry_id())
                .map(|r| {
                    if !r.curr.is_empty() {
                        r.curr.clone()
                    } else {
                        r.prev.clone()
                    }
                })
                .unwrap_or_default()
        });
        // Fallback automático: si la app aún no registró nodos semánticos, listar áreas visibles de egui
        if nodes.is_empty() {
            let areas = ctx.memory(|m| m.areas().visible_layer_ids());
            for (idx, layer) in areas.into_iter().enumerate() {
                if let Some(rect) = ctx.memory(|m| m.area_rect(layer.id)) {
                    let name = format!("layer_{idx}_{:?}", layer.order);
                    nodes.push(InspectNode {
                        id: format!("auto_layer_{idx}"),
                        name,
                        parent: None,
                        rect,
                        padding: [0.0; 4],
                        margin: [0.0; 4],
                        meta: format!("order={:?}", layer.order),
                    });
                }
            }
        }
        nodes
    }

    /// Dibuja el overlay del selector visual y la ventana flotante de DevTools.
    pub fn show(&mut self, ctx: &egui::Context) {
        if !self.open {
            #[cfg(debug_assertions)]
            ctx.set_debug_on_hover(false);
            return;
        }
        #[cfg(debug_assertions)]
        ctx.set_debug_on_hover(self.debug_hover_wireframe);

        let nodes = self.snapshot_nodes(ctx);
        let overlay = ctx.layer_painter(LayerId::new(
            Order::Debug,
            egui::Id::new("egui_devtools_overlay"),
        ));

        // Selector visual estilo Chrome Elements / Nuxt DevTools
        if self.picking {
            let pointer = ctx.pointer_hover_pos();
            let over_panel = pointer
                .zip(self.devtools_win_rect)
                .is_some_and(|(pt, r)| r.contains(pt));
            let hit = pointer
                .filter(|_| !over_panel)
                .and_then(|pt| hit_test(&nodes, pt))
                .cloned();
            if let Some(ref node) = hit {
                paint_box_model(&overlay, node, true);
                if ctx.input(|i| i.pointer.primary_clicked()) && !over_panel {
                    self.selected_id = Some(node.id.clone());
                    self.picking = false;
                    self.active_tab = DevToolsTab::Inspector;
                }
            }
        } else if let Some(ref sel_id) = self.selected_id {
            if let Some(node) = nodes.iter().find(|n| &n.id == sel_id) {
                paint_box_model(&overlay, node, false);
            }
        }

        let mut open = self.open;
        let (avg_ms, min_ms, max_ms, fps) = self.frame_stats();
        let lang = self.lang;
        let copied_active = self.copied_until.is_some_and(|t| Instant::now() < t);

        let win_resp = egui::Window::new("egui DevTools")
            .open(&mut open)
            .resizable(true)
            .default_size([560.0, 460.0])
            .min_size([380.0, 280.0])
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let pick_label = if self.picking {
                        t(lang, "Seleccionando… (clic / Esc)", "Picking… (click / Esc)")
                    } else {
                        t(lang, "⌖ Inspeccionar", "⌖ Pick element")
                    };
                    if ui
                        .add(
                            Button::new(RichText::new(pick_label).strong().color(
                                if self.picking {
                                    Color32::BLACK
                                } else {
                                    Color32::WHITE
                                },
                            ))
                            .fill(if self.picking {
                                Color32::from_rgb(56, 189, 248)
                            } else {
                                Color32::from_rgb(42, 42, 50)
                            })
                            .rounding(Rounding::same(6.0)),
                        )
                        .clicked()
                    {
                        self.picking = !self.picking;
                    }

                    ui.separator();
                    if ui
                        .selectable_label(self.lang == Lang::Es, "ES")
                        .clicked()
                    {
                        self.lang = Lang::Es;
                    }
                    if ui
                        .selectable_label(self.lang == Lang::En, "EN")
                        .clicked()
                    {
                        self.lang = Lang::En;
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("{fps:.0} FPS · {avg_ms:.1} ms"))
                                .size(11.5)
                                .monospace()
                                .color(if avg_ms <= 17.5 {
                                    Color32::from_rgb(74, 222, 128)
                                } else if avg_ms <= 34.0 {
                                    Color32::from_rgb(250, 204, 21)
                                } else {
                                    Color32::from_rgb(248, 113, 113)
                                }),
                        );
                    });
                });

                ui.horizontal(|ui| {
                    for (tab, label) in [
                        (DevToolsTab::Inspector, t(lang, "Inspector", "Inspector")),
                        (DevToolsTab::Styles, t(lang, "Estilos / Tema", "Styles / Theme")),
                        (DevToolsTab::Memory, t(lang, "Texturas / Memoria", "Textures / Memory")),
                        (DevToolsTab::Performance, t(lang, "Rendimiento", "Performance")),
                    ] {
                        if ui.selectable_label(self.active_tab == tab, label).clicked() {
                            self.active_tab = tab;
                        }
                    }
                });
                ui.separator();

                ScrollArea::both().show(ui, |ui| match self.active_tab {
                    DevToolsTab::Inspector => {
                        self.render_inspector_tab(ui, ctx, &nodes, copied_active);
                    }
                    DevToolsTab::Styles => {
                        ctx.style_ui(ui, ctx.theme());
                    }
                    DevToolsTab::Memory => {
                        ui.collapsing(t(lang, "Texturas GPU", "GPU Textures"), |ui| {
                            ctx.texture_ui(ui);
                        });
                        ui.add_space(6.0);
                        ui.collapsing(t(lang, "Memoria egui", "egui Memory"), |ui| {
                            ctx.memory_ui(ui);
                        });
                    }
                    DevToolsTab::Performance => {
                        self.render_performance_tab(ui, avg_ms, min_ms, max_ms, fps);
                    }
                });
            });

        self.devtools_win_rect = win_resp.map(|r| r.response.rect);
        self.open = open;
    }

    fn render_inspector_tab(
        &mut self,
        ui: &mut Ui,
        ctx: &egui::Context,
        nodes: &[InspectNode],
        copied_active: bool,
    ) {
        let lang = self.lang;
        if nodes.is_empty() {
            ui.label(t(
                lang,
                "Sin nodos registrados aún. Usa egui_devtools::track_rect(...).",
                "No nodes registered yet. Use egui_devtools::track_rect(...).",
            ));
            return;
        }

        let sel_idx = self
            .selected_id
            .as_deref()
            .and_then(|id| nodes.iter().position(|n| n.id == id))
            .unwrap_or(0);
        let selected = &nodes[sel_idx];
        let path = build_hierarchy_path(nodes, &selected.id);

        // Breadcrumbs + navegación Parent / Children
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(t(lang, "Ruta:", "Path:")).size(11.5).weak());
            for (i, seg_id) in path.iter().enumerate() {
                if i > 0 {
                    ui.label(RichText::new(">").weak());
                }
                let seg_name = nodes
                    .iter()
                    .find(|n| &n.id == seg_id)
                    .map(|n| n.name.as_str())
                    .unwrap_or(seg_id);
                if ui
                    .selectable_label(seg_id == &selected.id, RichText::new(seg_name).monospace())
                    .clicked()
                {
                    self.selected_id = Some(seg_id.clone());
                }
            }
        });

        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            let parent_id = selected.parent.clone();
            if ui
                .add_enabled(
                    parent_id.is_some(),
                    Button::new(t(lang, "↑ Padre", "↑ Parent")).small(),
                )
                .clicked()
            {
                self.selected_id = parent_id;
            }

            let copy_lbl = if copied_active {
                t(lang, "✓ ¡Copiado!", "✓ Copied!")
            } else {
                t(lang, "Copiar informe", "Copy report")
            };
            if ui.button(copy_lbl).clicked() {
                let report = format_node_report(selected, &path, nodes);
                ctx.copy_text(report);
                self.copied_until = Some(Instant::now() + Duration::from_secs(2));
            }

            #[cfg(debug_assertions)]
            ui.checkbox(
                &mut self.debug_hover_wireframe,
                t(lang, "Wireframe egui (debug)", "egui wireframe (debug)"),
            );
        });

        let children: Vec<&InspectNode> = nodes
            .iter()
            .filter(|n| n.parent.as_deref() == Some(selected.id.as_str()))
            .collect();
        if !children.is_empty() {
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(t(lang, "Hijos:", "Children:")).size(11.5).weak());
                for ch in children {
                    if ui
                        .small_button(format!("{} ({:.0}×{:.0})", ch.name, ch.rect.width(), ch.rect.height()))
                        .clicked()
                    {
                        self.selected_id = Some(ch.id.clone());
                    }
                }
            });
        }

        ui.add_space(8.0);
        egui::Frame::none()
            .fill(Color32::from_rgb(24, 24, 29))
            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(52, 52, 62)))
            .rounding(Rounding::same(8.0))
            .inner_margin(10.0)
            .show(ui, |ui| {
                ui.label(
                    RichText::new(format!(
                        "{}  ({:.1} × {:.1})",
                        selected.name,
                        selected.rect.width(),
                        selected.rect.height()
                    ))
                    .strong()
                    .color(Color32::from_rgb(56, 189, 248)),
                );
                ui.label(
                    RichText::new(format!("ID: {}", selected.id))
                        .size(11.5)
                        .monospace(),
                );
                ui.label(
                    RichText::new(format!(
                        "Rect: x={:.1}, y={:.1}, w={:.1}, h={:.1}",
                        selected.rect.left(),
                        selected.rect.top(),
                        selected.rect.width(),
                        selected.rect.height()
                    ))
                    .size(11.5)
                    .monospace(),
                );
                ui.label(
                    RichText::new(format!(
                        "Padding [L,R,T,B]: {:?}   Margin [L,R,T,B]: {:?}",
                        selected.padding, selected.margin
                    ))
                    .size(11.5)
                    .monospace(),
                );
                if !selected.meta.is_empty() {
                    ui.label(
                        RichText::new(format!("Meta: {}", selected.meta))
                            .size(11.5)
                            .monospace(),
                    );
                }
            });

        ui.add_space(8.0);
        ui.collapsing(t(lang, "Árbol completo de elementos", "Full element tree"), |ui| {
            for node in nodes {
                let depth = build_hierarchy_path(nodes, &node.id).len().saturating_sub(1);
                let indent = "  ".repeat(depth);
                let is_sel = node.id == selected.id;
                if ui
                    .selectable_label(
                        is_sel,
                        RichText::new(format!(
                            "{indent}{}  {:.0}×{:.0}",
                            node.name,
                            node.rect.width(),
                            node.rect.height()
                        ))
                        .monospace()
                        .size(11.5),
                    )
                    .clicked()
                {
                    self.selected_id = Some(node.id.clone());
                }
            }
        });

        ui.add_space(6.0);
        ui.collapsing(t(lang, "Inspector interno de egui", "Internal egui inspection"), |ui| {
            ctx.inspection_ui(ui);
        });
    }

    fn render_performance_tab(
        &self,
        ui: &mut Ui,
        avg_ms: f32,
        min_ms: f32,
        max_ms: f32,
        fps: f32,
    ) {
        let lang = self.lang;
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("{} {fps:.1}", t(lang, "FPS medio:", "Avg FPS:"))).strong());
            ui.separator();
            ui.label(format!("Avg: {avg_ms:.2} ms"));
            ui.label(format!("Min: {min_ms:.2} ms"));
            ui.label(format!("Max: {max_ms:.2} ms"));
        });
        ui.add_space(8.0);
        ui.label(
            RichText::new(t(
                lang,
                "Historial de frame time (últimos 120 frames, línea roja = 16.6 ms / 60 FPS)",
                "Frame time history (last 120 frames, red line = 16.6 ms / 60 FPS)",
            ))
            .size(11.5)
            .weak(),
        );
        ui.add_space(4.0);

        let w = ui.available_width().max(240.0);
        let h = 140.0_f32;
        let (rect, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
        let p = ui.painter();
        p.rect_filled(rect, Rounding::same(6.0), Color32::from_rgb(20, 20, 24));
        p.rect_stroke(
            rect,
            Rounding::same(6.0),
            Stroke::new(1.0_f32, Color32::from_rgb(48, 48, 56)),
        );

        let max_scale = max_ms.max(33.3);
        let y_60 = rect.bottom() - (16.6 / max_scale).clamp(0.0, 1.0) * (rect.height() - 8.0) - 4.0;
        p.line_segment(
            [pos2(rect.left(), y_60), pos2(rect.right(), y_60)],
            Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 64, 80, 150)),
        );

        let bar_w = (rect.width() / MAX_FRAME_SAMPLES as f32).max(2.0);
        for (i, &ms) in self.frame_times_ms.iter().enumerate() {
            let x = rect.left() + i as f32 * bar_w;
            let frac = (ms / max_scale).clamp(0.02, 1.0);
            let bh = frac * (rect.height() - 8.0);
            let col = if ms <= 17.5 {
                Color32::from_rgb(74, 222, 128)
            } else if ms <= 34.0 {
                Color32::from_rgb(250, 204, 21)
            } else {
                Color32::from_rgb(248, 113, 113)
            };
            p.rect_filled(
                Rect::from_min_max(
                    pos2(x, rect.bottom() - bh - 4.0),
                    pos2(x + bar_w - 1.0, rect.bottom() - 4.0),
                ),
                Rounding::same(1.0),
                col,
            );
        }
    }
}

pub fn hit_test(nodes: &[InspectNode], pointer: egui::Pos2) -> Option<&InspectNode> {
    nodes
        .iter()
        .filter(|n| n.rect.contains(pointer))
        .min_by(|a, b| {
            let area_a = a.rect.width() * a.rect.height();
            let area_b = b.rect.width() * b.rect.height();
            area_a.total_cmp(&area_b)
        })
}

pub fn build_hierarchy_path(nodes: &[InspectNode], target_id: &str) -> Vec<String> {
    let mut path = Vec::new();
    let mut cur = Some(target_id.to_string());
    let mut guard = 0usize;
    while let Some(id) = cur {
        guard += 1;
        if guard > 32 || path.contains(&id) {
            break;
        }
        path.push(id.clone());
        cur = nodes
            .iter()
            .find(|n| n.id == id)
            .and_then(|n| n.parent.clone());
    }
    path.reverse();
    path
}

pub fn format_node_report(node: &InspectNode, path: &[String], nodes: &[InspectNode]) -> String {
    let names: Vec<&str> = path
        .iter()
        .map(|id| {
            nodes
                .iter()
                .find(|n| &n.id == id)
                .map(|n| n.name.as_str())
                .unwrap_or(id.as_str())
        })
        .collect();
    let mut out = format!(
        "Element: {}\nID: {}\nPath: {}\nRect: x={:.1}, y={:.1}, w={:.1}, h={:.1}\nPadding: {:?}\nMargin: {:?}",
        node.name,
        node.id,
        names.join(" > "),
        node.rect.left(),
        node.rect.top(),
        node.rect.width(),
        node.rect.height(),
        node.padding,
        node.margin
    );
    if !node.meta.is_empty() {
        out.push_str(&format!("\nMeta: {}", node.meta));
    }
    out
}

fn paint_box_model(p: &egui::Painter, node: &InspectNode, active_pick: bool) {
    let [ml, mr, mt, mb] = node.margin;
    let margin_rect = Rect::from_min_max(
        pos2(node.rect.left() - ml, node.rect.top() - mt),
        pos2(node.rect.right() + mr, node.rect.bottom() + mb),
    );
    if ml + mr + mt + mb > 0.0 {
        p.rect_filled(
            margin_rect,
            Rounding::ZERO,
            Color32::from_rgba_unmultiplied(246, 178, 107, if active_pick { 70 } else { 32 }),
        );
    }

    let [pl, pr, pt, pb] = node.padding;
    if pl + pr + pt + pb > 0.0 {
        p.rect_filled(
            node.rect,
            Rounding::ZERO,
            Color32::from_rgba_unmultiplied(147, 196, 125, if active_pick { 72 } else { 32 }),
        );
    }
    let content_rect = Rect::from_min_max(
        pos2(node.rect.left() + pl, node.rect.top() + pt),
        pos2(node.rect.right() - pr, node.rect.bottom() - pb),
    );
    p.rect_filled(
        content_rect,
        Rounding::ZERO,
        Color32::from_rgba_unmultiplied(111, 168, 220, if active_pick { 80 } else { 28 }),
    );
    p.rect_stroke(
        node.rect,
        Rounding::same(2.0),
        Stroke::new(
            if active_pick { 1.8_f32 } else { 1.2_f32 },
            Color32::from_rgb(56, 189, 248),
        ),
    );

    if active_pick {
        let label = format!(
            "{} · {:.0}×{:.0}",
            node.name,
            node.rect.width(),
            node.rect.height()
        );
        let font = egui::FontId::monospace(11.5);
        let galley = p.layout_no_wrap(label, font, Color32::WHITE);
        let pad = vec2(6.0, 3.0);
        let tag_size = galley.size() + pad * 2.0;
        let top = (node.rect.top() - tag_size.y - 4.0).max(4.0);
        let tag_rect = Rect::from_min_size(pos2(node.rect.left().max(4.0), top), tag_size);
        p.rect_filled(tag_rect, Rounding::same(4.0), Color32::from_rgb(24, 24, 27));
        p.rect_stroke(
            tag_rect,
            Rounding::same(4.0),
            Stroke::new(1.0_f32, Color32::from_rgb(56, 189, 248)),
        );
        p.galley(tag_rect.min + pad, galley, Color32::WHITE);
    }
}

fn t<'a>(lang: Lang, es: &'a str, en: &'a str) -> &'a str {
    match lang {
        Lang::Es => es,
        Lang::En => en,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_starts_closed_and_toggles() {
        let mut dt = DevTools::default();
        assert!(!dt.is_open());
        dt.toggle();
        assert!(dt.is_open());
        dt.set_open(false);
        assert!(!dt.is_open());
    }

    #[test]
    fn with_lang_switches_labels_es_en() {
        let mut dt = DevTools::with_lang(Lang::En);
        assert_eq!(dt.lang(), Lang::En);
        assert_eq!(t(dt.lang(), "Padre", "Parent"), "Parent");
        dt.set_lang(Lang::Es);
        assert_eq!(t(dt.lang(), "Padre", "Parent"), "Padre");
    }

    #[test]
    fn hit_test_prefers_deepest_smallest_node_and_builds_path() {
        let nodes = vec![
            InspectNode {
                id: "root".into(),
                name: "root".into(),
                parent: None,
                rect: Rect::from_min_max(pos2(0.0, 0.0), pos2(1000.0, 800.0)),
                padding: [0.0; 4],
                margin: [0.0; 4],
                meta: String::new(),
            },
            InspectNode {
                id: "player".into(),
                name: "player_bar".into(),
                parent: Some("root".into()),
                rect: Rect::from_min_max(pos2(0.0, 700.0), pos2(1000.0, 800.0)),
                padding: [16.0, 16.0, 8.0, 8.0],
                margin: [0.0; 4],
                meta: "role=controls".into(),
            },
        ];
        let hit = hit_test(&nodes, pos2(50.0, 750.0)).expect("hit");
        assert_eq!(hit.id, "player");
        let path = build_hierarchy_path(&nodes, "player");
        assert_eq!(path, vec!["root", "player"]);

        let report = format_node_report(hit, &path, &nodes);
        assert!(report.contains("Path: root > player_bar"));
        assert!(report.contains("Meta: role=controls"));
    }

    #[test]
    fn tracks_frame_time_stats_and_caps_history() {
        let mut dt = DevTools::default();
        for _ in 0..200 {
            dt.record_frame_ms(16.0);
        }
        assert_eq!(dt.frame_times_ms.len(), MAX_FRAME_SAMPLES);
        let (avg, min_v, max_v, fps) = dt.frame_stats();
        assert!((avg - 16.0).abs() < 0.01);
        assert!((min_v - 16.0).abs() < 0.01);
        assert!((max_v - 16.0).abs() < 0.01);
        assert!((fps - 62.5).abs() < 0.1);
    }
}
