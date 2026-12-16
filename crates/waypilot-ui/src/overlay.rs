use std::cell::RefCell;
use std::f64::consts::PI;
use std::rc::Rc;

use gtk4::cairo;
use gtk4::glib::translate::ToGlibPtr;
use gtk4::pango;
use gtk4::prelude::*;
use waypilot_core::annotations::{Annotation, AnnotationKind};
use waypilot_core::theme::OmarchyTheme;

use crate::layer_shell::{self, Edge, KeyboardMode, Layer};

unsafe extern "C" {
    fn pango_cairo_show_layout(cr: *mut cairo::ffi::cairo_t, layout: *mut pango::ffi::PangoLayout);
}

fn show_pango_layout(cr: &cairo::Context, layout: &pango::Layout) {
    // SAFETY: `cr` and `layout` are valid live Cairo and Pango pointers during the draw callback.
    unsafe {
        pango_cairo_show_layout(cr.to_raw_none(), layout.to_glib_none().0);
    }
}

/// Manages the transparent, 100% click-through full-monitor `wlr-layer-shell` surface
/// rendering tactical corner-bracket reticles and Pango-shaped Omarchy callout pills.
#[derive(Clone)]
pub struct AnnotationOverlay {
    window: gtk4::Window,
    drawing_area: gtk4::DrawingArea,
    annotations: Rc<RefCell<Vec<Annotation>>>,
    theme: Rc<RefCell<OmarchyTheme>>,
}

impl AnnotationOverlay {
    pub fn new(app: &gtk4::Application, initial_theme: OmarchyTheme) -> Self {
        let window = gtk4::Window::builder()
            .application(app)
            .title("Waypilot Visual Guidance Overlay")
            .decorated(false)
            // Let layer-shell's four-edge configure override GTK's 200×200
            // natural size. A fixed window clips monitor-local reticles.
            .resizable(true)
            .can_target(false)
            .focusable(false)
            .build();
        window.add_css_class("waypilot-overlay");

        if layer_shell::init_window(&window, Layer::Overlay, "waypilot-overlay") {
            for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
                layer_shell::set_anchor(&window, edge, true);
            }
            // -1 covers the full physical output (ignoring top bar exclusive zones)
            // so monitor-local logical coordinates align 1:1 with screen pixels.
            layer_shell::set_exclusive_zone(&window, -1);
            layer_shell::set_keyboard_mode(&window, KeyboardMode::None);
        } else {
            window.set_default_size(960, 540);
        }

        window.connect_realize(apply_empty_input_region);
        window.connect_map(apply_empty_input_region);

        let annotations: Rc<RefCell<Vec<Annotation>>> = Rc::new(RefCell::new(Vec::new()));
        let theme = Rc::new(RefCell::new(initial_theme));

        let drawing_area = gtk4::DrawingArea::builder()
            .hexpand(true)
            .vexpand(true)
            .can_target(false)
            .focusable(false)
            .build();

        let ann_ref = Rc::clone(&annotations);
        let theme_ref = Rc::clone(&theme);
        drawing_area.set_draw_func(move |area, cr, width, height| {
            cr.set_operator(cairo::Operator::Clear);
            let _ = cr.paint();
            cr.set_operator(cairo::Operator::Over);

            let current_theme = theme_ref.borrow();
            let canvas_size = (f64::from(width.max(320)), f64::from(height.max(240)));
            for item in ann_ref.borrow().iter() {
                draw_annotation(area, cr, item, &current_theme, canvas_size);
            }
        });

        window.set_child(Some(&drawing_area));

        Self {
            window,
            drawing_area,
            annotations,
            theme,
        }
    }

    pub fn pin_to_monitor(&self, connector_name: &str) -> bool {
        layer_shell::bind_to_connector(&self.window, connector_name)
    }

    pub fn set_annotations(&self, next: Vec<Annotation>) {
        let is_empty = next.is_empty();
        *self.annotations.borrow_mut() = next;
        if is_empty {
            self.window.set_visible(false);
        } else {
            self.window.set_visible(true);
            apply_empty_input_region(&self.window);
            self.drawing_area.queue_draw();
        }
    }

    pub fn update_theme(&self, next_theme: OmarchyTheme) {
        *self.theme.borrow_mut() = next_theme;
        if self.window.is_visible() {
            self.drawing_area.queue_draw();
        }
    }

    pub fn close(&self) {
        self.window.close();
    }
}

#[test]
#[ignore = "requires an isolated layer-shell compositor with a headless output"]
fn ribbon_reticle_reaches_the_far_side_of_the_output() {
    use gtk4::{gio, glib};
    use waypilot_core::context::LogicalRect;
    gtk4::init().unwrap();
    let app = gtk4::Application::builder()
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(gio::Cancellable::NONE).unwrap();
    let monitor = gtk4::gdk::Display::default()
        .unwrap()
        .monitors()
        .item(0)
        .unwrap()
        .downcast::<gtk4::gdk::Monitor>()
        .unwrap();
    let name = monitor.connector().unwrap();
    assert!(name.starts_with("HEADLESS-"));
    let geometry = monitor.geometry();
    let theme = OmarchyTheme::default();
    let css = gtk4::CssProvider::new();
    css.load_from_string(&theme.to_gtk_css());
    gtk4::style_context_add_provider_for_display(
        &monitor.display(),
        &css,
        gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
    let overlay = AnnotationOverlay::new(&app, theme);
    assert!(overlay.pin_to_monitor(&name));
    let mut cue = Annotation {
        id: "view".into(),
        label: "View".into(),
        kind: AnnotationKind::ActionPreview,
        confidence: 0.95,
        target_bounds: LogicalRect::new(f64::from(geometry.width() - 150), 81., 32., 12.),
    };
    let settle = || {
        let main = glib::MainLoop::new(None, false);
        let done = main.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(800), move || done.quit());
        main.run();
    };
    for kind in [AnnotationKind::Ring, AnnotationKind::ActionPreview] {
        cue.kind = kind;
        overlay.set_annotations(vec![cue.clone()]);
        settle();
        let area = &overlay.drawing_area;
        assert!(area.is_mapped());
        assert_eq!(
            (area.width(), area.height()),
            (geometry.width(), geometry.height())
        );
        overlay.set_annotations(vec![]);
        assert!(!area.is_mapped());
    }
    overlay.close();
}

fn apply_empty_input_region(window: &gtk4::Window) {
    if let Some(surface) = window.surface() {
        let empty_region = cairo::Region::create();
        surface.set_input_region(&empty_region);
    }
}

fn draw_annotation(
    area: &gtk4::DrawingArea,
    cr: &cairo::Context,
    ann: &Annotation,
    theme: &OmarchyTheme,
    canvas_size: (f64, f64),
) {
    let rect = ann.target_bounds;
    let (ar, ag, ab) = OmarchyTheme::parse_rgb_f64(&theme.accent);
    let (gr, gg, gb) = OmarchyTheme::parse_rgb_f64(&theme.green);
    let (yr, yg, yb) = OmarchyTheme::parse_rgb_f64(&theme.yellow);
    let (br, bg, bb) = OmarchyTheme::parse_rgb_f64(&theme.background);
    let (fr, fg, fb) = OmarchyTheme::parse_rgb_f64(&theme.foreground);

    match ann.kind {
        AnnotationKind::Ring | AnnotationKind::ActionPreview => {
            let (gr, gg, gb) = if ann.kind == AnnotationKind::ActionPreview {
                (yr, yg, yb)
            } else {
                (gr, gg, gb)
            };
            let pad = 5.0;
            let rx = rect.x - pad;
            let ry = rect.y - pad;
            let rw = (rect.width + pad * 2.0).max(16.0);
            let rh = (rect.height + pad * 2.0).max(16.0);
            let rad = f64::from(theme.corner_radius);

            // 1. Subtle translucent highlight wash over target element
            cr.set_source_rgba(ar, ag, ab, 0.12);
            draw_rounded_rect(cr, rx, ry, rw, rh, rad);
            let _ = cr.fill();

            // 2. Hairline inner bounding frame
            cr.set_line_width(1.0);
            cr.set_source_rgba(gr, gg, gb, 0.45);
            draw_rounded_rect(cr, rx, ry, rw, rh, rad);
            let _ = cr.stroke();

            // 3. Tactical corner brackets (`┌ ┐ └ ┘`) for razor-sharp visual focus
            let bracket = (rw.min(rh) * 0.34).clamp(6.0, 14.0);
            cr.set_line_width(2.2);
            cr.set_source_rgba(gr, gg, gb, 0.98);
            draw_corner_brackets(cr, rx - 1.0, ry - 1.0, rw + 2.0, rh + 2.0, bracket);

            // 4. Smart edge-aware Pango callout pill + leader stem
            draw_smart_callout(
                area,
                cr,
                &ann.label,
                (rx, ry, rw, rh),
                canvas_size,
                (br, bg, bb),
                (gr, gg, gb),
                (fr, fg, fb),
                theme.corner_radius.min(4),
            );
        }
        AnnotationKind::Arrow { from_offset } => {
            let (tx, ty) = rect.center();
            let sx = (tx + from_offset.0).clamp(16.0, canvas_size.0 - 16.0);
            let sy = (ty + from_offset.1).clamp(16.0, canvas_size.1 - 16.0);

            cr.set_line_width(2.0);
            cr.set_source_rgba(yr, yg, yb, 0.95);
            cr.move_to(sx, sy);
            cr.line_to(tx, ty);
            let _ = cr.stroke();

            let angle = (ty - sy).atan2(tx - sx);
            let head_len = 10.0;
            let wing = 0.45;
            cr.move_to(tx, ty);
            cr.line_to(
                tx - head_len * (angle - wing).cos(),
                ty - head_len * (angle - wing).sin(),
            );
            cr.line_to(
                tx - head_len * (angle + wing).cos(),
                ty - head_len * (angle + wing).sin(),
            );
            cr.close_path();
            let _ = cr.fill();
        }
        AnnotationKind::StepBadge { step_number } => {
            let cx = (rect.x - 15.0).max(16.0);
            let cy = rect.y + rect.height * 0.5;
            cr.arc(cx, cy, 11.0, 0.0, 2.0 * PI);
            cr.set_source_rgba(ar, ag, ab, 0.96);
            let _ = cr.fill_preserve();
            cr.set_line_width(1.2);
            cr.set_source_rgba(br, bg, bb, 1.0);
            let _ = cr.stroke();

            let layout = area.create_pango_layout(Some(&step_number.to_string()));
            let font_desc = pango::FontDescription::from_string("JetBrainsMono Nerd Font Bold 9");
            layout.set_font_description(Some(&font_desc));
            let (tw, th) = layout.pixel_size();
            cr.set_source_rgba(br, bg, bb, 1.0);
            cr.move_to(cx - f64::from(tw) * 0.5, cy - f64::from(th) * 0.5);
            show_pango_layout(cr, &layout);
        }
    }
}

fn draw_corner_brackets(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, len: f64) {
    // Top-left
    cr.move_to(x, y + len);
    cr.line_to(x, y);
    cr.line_to(x + len, y);
    // Top-right
    cr.move_to(x + w - len, y);
    cr.line_to(x + w, y);
    cr.line_to(x + w, y + len);
    // Bottom-right
    cr.move_to(x + w, y + h - len);
    cr.line_to(x + w, y + h);
    cr.line_to(x + w - len, y + h);
    // Bottom-left
    cr.move_to(x + len, y + h);
    cr.line_to(x, y + h);
    cr.line_to(x, y + h - len);
    let _ = cr.stroke();
}

#[allow(clippy::too_many_arguments)]
fn draw_smart_callout(
    area: &gtk4::DrawingArea,
    cr: &cairo::Context,
    text: &str,
    target: (f64, f64, f64, f64),
    canvas_size: (f64, f64),
    bg_rgb: (f64, f64, f64),
    accent_rgb: (f64, f64, f64),
    fg_rgb: (f64, f64, f64),
    radius: u32,
) {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return;
    }

    let layout = area.create_pango_layout(Some(trimmed));
    let font_desc = pango::FontDescription::from_string("JetBrainsMono Nerd Font Bold 9.5");
    layout.set_font_description(Some(&font_desc));
    let (tw, th) = layout.pixel_size();

    let pad_x = 9.0;
    let pad_y = 4.0;
    let pill_w = f64::from(tw) + pad_x * 2.0 + 4.0;
    let pill_h = f64::from(th) + pad_y * 2.0;

    let (rx, ry, rw, rh) = target;
    let gap = 10.0;

    // Place callout above target if room exists below the Omarchy top bar (>= 44px), otherwise below.
    let place_above = ry - gap - pill_h >= 40.0;
    let pill_y = if place_above {
        ry - gap - pill_h
    } else {
        (ry + rh + gap).min(canvas_size.1 - pill_h - 8.0)
    };
    let pill_x = rx.clamp(8.0, (canvas_size.0 - pill_w - 8.0).max(8.0));

    // Leader line + anchor dot linking reticle to callout pill
    let anchor_x = (rx + (rw * 0.5).min(22.0)).clamp(pill_x + 6.0, pill_x + pill_w - 6.0);
    let (reticle_edge_y, pill_edge_y) = if place_above {
        (ry - 1.0, pill_y + pill_h)
    } else {
        (ry + rh + 1.0, pill_y)
    };
    cr.set_line_width(1.4);
    cr.set_source_rgba(accent_rgb.0, accent_rgb.1, accent_rgb.2, 0.85);
    cr.move_to(anchor_x, reticle_edge_y);
    cr.line_to(anchor_x, pill_edge_y);
    let _ = cr.stroke();

    cr.arc(anchor_x, reticle_edge_y, 2.4, 0.0, 2.0 * PI);
    let _ = cr.fill();

    // Dark Omarchy callout pill surface + 1px hairline border + left 3px accent bar
    draw_rounded_rect(cr, pill_x, pill_y, pill_w, pill_h, f64::from(radius));
    cr.set_source_rgba(bg_rgb.0, bg_rgb.1, bg_rgb.2, 0.95);
    let _ = cr.fill_preserve();
    cr.set_line_width(1.0);
    cr.set_source_rgba(accent_rgb.0, accent_rgb.1, accent_rgb.2, 0.90);
    let _ = cr.stroke();

    cr.rectangle(pill_x, pill_y, 3.0, pill_h);
    cr.set_source_rgba(accent_rgb.0, accent_rgb.1, accent_rgb.2, 1.0);
    let _ = cr.fill();

    // Crisp Pango text
    cr.set_source_rgba(fg_rgb.0, fg_rgb.1, fg_rgb.2, 1.0);
    cr.move_to(pill_x + pad_x + 3.0, pill_y + pad_y);
    show_pango_layout(cr, &layout);
}

fn draw_rounded_rect(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let radius = r.min(w * 0.5).min(h * 0.5);
    if radius <= 0.5 {
        cr.rectangle(x, y, w, h);
        return;
    }
    cr.new_sub_path();
    cr.arc(x + w - radius, y + radius, radius, -PI * 0.5, 0.0);
    cr.arc(x + w - radius, y + h - radius, radius, 0.0, PI * 0.5);
    cr.arc(x + radius, y + h - radius, radius, PI * 0.5, PI);
    cr.arc(x + radius, y + radius, radius, PI, PI * 1.5);
    cr.close_path();
}
