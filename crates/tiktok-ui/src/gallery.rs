//! The token gallery: the visual review surface for Phase 1.
//!
//! It is deliberately a normal route, not a hidden debug window. A reviewer can
//! reach it from the nav rail or with `G`, tab through every control, and see
//! all six capability states in one place.
//!
//! Token names and colour keys stay verbatim: they are the vocabulary of the
//! design system, not prose. Headings, hints and sample copy are localized.

use egui::{Color32, RichText, Sense, Ui, Vec2};

use crate::CapabilityState;
use crate::Language;
use crate::color;
use crate::theme::Theme;
use crate::widgets;
use tiktok_core::Barrier;

/// Draw the gallery. `measured_settle_ms` is the live pager measurement (if a
/// snap has completed); the static token is always shown next to it.
pub fn ui(ui: &mut Ui, theme: &Theme, language: Language, measured_settle_ms: Option<f32>) {
    let l = language;
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(theme.space.s2);
            ui.label(
                RichText::new(l.pick("Thư viện token", "Token gallery"))
                    .font(crate::theme::bold(theme.type_.hero))
                    .color(theme.colours.text_primary),
            );
            widgets::hint(
                ui,
                theme,
                l.pick(
                    "Token của chúng ta, không phải tài sản của TikTok. Tối là mặc định; sáng là công dân hạng nhất. Bị chặn là xám, không bao giờ đỏ.",
                    "Our tokens, not TikTok's assets. Dark is the default; light is first-class. \
                     Gated is grey, never red.",
                ),
            );
            ui.add_space(theme.space.s4);

            colours(ui, theme, l);
            ui.add_space(theme.space.s6);
            type_scale(ui, theme, l);
            ui.add_space(theme.space.s6);
            shape_and_motion(ui, theme, l, measured_settle_ms);
            ui.add_space(theme.space.s6);
            glass(ui, theme, l);
            ui.add_space(theme.space.s6);
            states(ui, theme, l);
            ui.add_space(theme.space.s6);
            keyboard(ui, theme, l);
            ui.add_space(theme.space.s6);
        });
}

fn colours(ui: &mut Ui, theme: &Theme, l: Language) {
    widgets::section_title(ui, theme, l.pick("Màu sắc", "Colour"));
    widgets::hint(
        ui,
        theme,
        l.pick(
            "bg/base, text, accent và token trạng thái. Access-controlled dùng state/gated.",
            "bg/base, text, accent and state tokens. Access-controlled uses state/gated.",
        ),
    );
    ui.add_space(theme.space.s3);

    let c = theme.colours;
    let swatches = [
        ("bg/base", c.bg_base),
        ("bg/elevated", c.bg_elevated),
        ("text/primary", c.text_primary),
        ("text/secondary", c.text_secondary),
        ("text/tertiary", c.text_tertiary),
        ("accent/brand", c.accent_brand),
        ("accent/secondary", c.accent_secondary),
        ("state/success", c.success),
        ("state/warn", c.warn),
        ("state/gated", c.gated),
        ("state/error", c.error),
        ("focus ring", c.focus),
    ];

    ui.horizontal_wrapped(|ui| {
        for (name, value) in swatches {
            swatch(ui, theme, name, value);
            ui.add_space(theme.space.s2);
        }
    });
}

fn swatch(ui: &mut Ui, theme: &Theme, name: &str, value: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(148.0, 68.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, theme.radii.md, value);
    let text = color::readable_text(value);
    painter.text(
        rect.left_top() + Vec2::new(10.0, 10.0),
        egui::Align2::LEFT_TOP,
        name,
        crate::theme::medium(12.0),
        text,
    );
    painter.text(
        rect.left_bottom() + Vec2::new(10.0, -10.0),
        egui::Align2::LEFT_BOTTOM,
        color::hex(value),
        crate::theme::medium(11.0),
        text,
    );
}

fn type_scale(ui: &mut Ui, theme: &Theme, l: Language) {
    widgets::section_title(ui, theme, l.pick("Kiểu chữ", "Type"));
    widgets::hint(
        ui,
        theme,
        "Caption 15 / author 16 / count 12 / nav 16 / section 18 / body 14 / title 20 / hero 28.",
    );
    ui.add_space(theme.space.s3);

    for (label, size) in [
        (
            l.pick(
                "Caption video — giao diện chính là video",
                "Video caption — the interface is the video",
            ),
            theme.type_.caption,
        ),
        (l.pick("@tên tác giả", "@author name"), theme.type_.author),
        (
            l.pick("2.4K số lượng hành động", "2.4K action count"),
            theme.type_.count,
        ),
        (
            l.pick("Mục điều hướng Dành cho bạn", "For You nav item"),
            theme.type_.nav,
        ),
        (
            l.pick("Bình luận (2.4K)", "Comments (2.4K)"),
            theme.type_.section,
        ),
        (
            l.pick(
                "Nội dung bình luận ở cỡ body",
                "Comment body copy at the body size",
            ),
            theme.type_.body,
        ),
        (
            l.pick("Tiêu đề trạng thái trống", "Empty-state title"),
            theme.type_.title,
        ),
        (l.pick("Tiêu đề trang", "Page title"), theme.type_.hero),
    ] {
        ui.label(
            RichText::new(label)
                .size(size)
                .color(theme.colours.text_primary),
        );
        ui.add_space(2.0);
    }
}

fn shape_and_motion(ui: &mut Ui, theme: &Theme, l: Language, measured_settle_ms: Option<f32>) {
    widgets::section_title(
        ui,
        theme,
        l.pick(
            "Hình dạng, khoảng cách và chuyển động",
            "Shape, spacing and motion",
        ),
    );
    ui.add_space(theme.space.s2);

    ui.horizontal_wrapped(|ui| {
        for (label, radius) in [
            ("radius/sm 6", theme.radii.sm),
            ("radius/md 12", theme.radii.md),
            ("radius/lg 20", theme.radii.lg),
        ] {
            let (rect, _) = ui.allocate_exact_size(Vec2::new(112.0, 54.0), Sense::hover());
            ui.painter().rect_filled(
                rect,
                egui::CornerRadius::same(radius),
                color::mix(
                    theme.colours.bg_elevated,
                    theme.colours.accent_secondary,
                    0.18,
                ),
            );
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                label,
                crate::theme::medium(12.0),
                theme.colours.text_primary,
            );
        }
        for (label, width) in [
            ("space/1 4", theme.space.s1),
            ("space/2 8", theme.space.s2),
            ("space/3 12", theme.space.s3),
            ("space/4 16", theme.space.s4),
            ("space/6 24", theme.space.s6),
        ] {
            let (rect, _) =
                ui.allocate_exact_size(Vec2::new(width.max(12.0), 54.0), Sense::hover());
            let painter = ui.painter();
            painter.rect_filled(
                rect,
                2,
                color::mix(theme.colours.bg_elevated, theme.colours.text_primary, 0.10),
            );
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                label,
                crate::theme::medium(10.0),
                theme.colours.text_secondary,
            );
        }
    });

    ui.add_space(theme.space.s3);
    egui::Grid::new("motion-table")
        .num_columns(3)
        .spacing(Vec2::new(24.0, 6.0))
        .show(ui, |ui| {
            for (event, value, curve) in [
                (
                    l.pick("Hover/nhấn", "Hover/press"),
                    format!("{:.0} ms", theme.motion.hover_ms),
                    "ease-out",
                ),
                (
                    l.pick("Menu/popover", "Menu/popover"),
                    format!("{:.0} ms", theme.motion.menu_ms),
                    "ease-out",
                ),
                (
                    l.pick("Ngăn bình luận", "Comment drawer"),
                    format!("{:.0} ms", theme.motion.drawer_ms),
                    "ease-in-out",
                ),
                (
                    l.pick("Snap feed", "Feed snap"),
                    format!("{:.0} ms", theme.motion.snap_ms),
                    "cubic-bezier(.2,.8,.2,1)",
                ),
                (
                    l.pick("Chuyển route", "Route change"),
                    format!("{:.0} ms", theme.motion.route_ms),
                    "cross-fade",
                ),
                (
                    l.pick("Tint môi trường", "Ambient tint"),
                    format!("{:.0} ms", theme.motion.ambient_ms),
                    "linear",
                ),
            ] {
                ui.label(
                    RichText::new(event)
                        .font(crate::theme::medium(theme.type_.body))
                        .color(theme.colours.text_primary),
                );
                ui.label(
                    RichText::new(value)
                        .font(crate::theme::medium(theme.type_.body))
                        .color(theme.colours.text_secondary),
                );
                ui.label(
                    RichText::new(curve)
                        .family(egui::FontFamily::Monospace)
                        .size(11.0)
                        .color(theme.colours.text_tertiary),
                );
                ui.end_row();
            }
        });

    ui.add_space(theme.space.s2);
    let measurement = match l {
        Language::Vi => measured_settle_ms
            .map(|ms| format!("đo được {ms:.0} ms"))
            .unwrap_or_else(|| "chưa đo snap nào".to_owned()),
        Language::En => measured_settle_ms
            .map(|ms| format!("measured {ms:.0} ms"))
            .unwrap_or_else(|| "no snap measured yet".to_owned()),
    };
    widgets::hint(
        ui,
        theme,
        &match l {
            Language::Vi => format!(
                "Spike 3: 775 ms. Mục tiêu giai đoạn 1: {:.0} ms. {measurement}. Giảm chuyển động nhảy tức thì.",
                theme.motion.snap_ms
            ),
            Language::En => format!(
                "Spike 3: 775 ms. Phase 1 target: {:.0} ms. {measurement}. Reduced motion jumps instantly.",
                theme.motion.snap_ms
            ),
        },
    );
}

fn glass(ui: &mut Ui, theme: &Theme, l: Language) {
    widgets::section_title(ui, theme, l.pick("Kính", "Glass"));
    let g = theme.glass;
    let enabled = match l {
        Language::Vi => {
            if g.enabled {
                "bật"
            } else {
                "nền đặc"
            }
        }
        Language::En => {
            if g.enabled {
                "enabled"
            } else {
                "solid fallback"
            }
        }
    };
    widgets::hint(
        ui,
        theme,
        &match l {
            Language::Vi => format!(
                "{enabled} · tối đa {} panel/khung · downsample {}× · {} lượt · bán kính {} · tint α {}",
                g.max_panels, g.downsample, g.passes, g.radius, g.tint_alpha
            ),
            Language::En => format!(
                "{enabled} · hard cap {} panels/frame · {}× downsample · {} passes · radius {} · tint α {}",
                g.max_panels, g.downsample, g.passes, g.radius, g.tint_alpha
            ),
        },
    );
    ui.add_space(theme.space.s2);
    ui.horizontal_wrapped(|ui| {
        for index in 1..=g.max_panels {
            let (rect, _) = ui.allocate_exact_size(Vec2::new(104.0, 54.0), Sense::hover());
            let painter = ui.painter();
            painter.rect_filled(
                rect,
                theme.radii.md,
                color::mix(
                    theme.colours.bg_elevated,
                    theme.colours.accent_secondary,
                    0.12,
                ),
            );
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                format!("panel {index}"),
                crate::theme::medium(12.0),
                theme.colours.text_secondary,
            );
        }
        let (rect, _) = ui.allocate_exact_size(Vec2::new(124.0, 54.0), Sense::hover());
        ui.painter().rect_filled(
            rect,
            theme.radii.md,
            Color32::from_rgba_unmultiplied(
                theme.colours.bg_elevated.r(),
                theme.colours.bg_elevated.g(),
                theme.colours.bg_elevated.b(),
                g.fallback_alpha,
            ),
        );
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            l.pick("panel 5 = đặc", "panel 5 = solid"),
            crate::theme::medium(11.0),
            theme.colours.text_tertiary,
        );
    });
    ui.add_space(theme.space.s2);
    widgets::hint(
        ui,
        theme,
        l.pick(
            "Pre-blur trên CPU, cắt theo panel bằng UV. Không phải shader framebuffer GL. Spike 4: một panel 1080×600 8.29 ms, tám panel 16.69 ms.",
            "CPU pre-blur, cropped per panel with UVs. Not a GL framebuffer shader. \
             Spike 4: one 1080×600 panel 8.29 ms, eight panels 16.69 ms.",
        ),
    );
}

fn states(ui: &mut Ui, theme: &Theme, l: Language) {
    widgets::section_title(
        ui,
        theme,
        l.pick("Trạng thái capability", "Capability states"),
    );
    widgets::hint(
        ui,
        theme,
        l.pick(
            "Khác biệt copy quan trọng nhất trong sản phẩm: bị chặn không phải trống, và cả hai đều không phải spinner.",
            "The most important copy distinction in the product: gated is not empty, and neither is a spinner.",
        ),
    );
    ui.add_space(theme.space.s3);

    let panels = [
        (
            CapabilityState::Available,
            l.pick("Khả dụng", "Available"),
            l.pick(
                "Control hoạt động trong bản này. Đây là trạng thái duy nhất chạy callback.",
                "The control works in this build. This is the only state that runs a callback.",
            ),
        ),
        (
            CapabilityState::Sample("anonymous SSR sample, typically 2 items"),
            l.pick("Mẫu", "Sample"),
            l.pick(
                "Đang hiển thị mẫu công khai của TikTok. Feed đầy đủ cần web client.",
                "Showing TikTok's public sample. The full feed requires the web client.",
            ),
        ),
        (
            CapabilityState::Gated(Barrier::Attestation),
            l.pick("Bị chặn — request có chữ ký", "Gated — signed request"),
            l.pick(
                "Bề mặt này cần request có chữ ký mà client chưa tạo cho route đó.",
                "This surface needs a signed request the client does not produce for that route.",
            ),
        ),
        (
            CapabilityState::Gated(Barrier::Authentication),
            l.pick("Bị chặn — xác thực", "Gated — authentication"),
            l.pick(
                "Đăng nhập trên tiktok.com. Client không thu thập thông tin đăng nhập.",
                "Sign in on tiktok.com. The client does not collect credentials.",
            ),
        ),
        (
            CapabilityState::Unverified("captions are read from the page, not a track"),
            l.pick("Chưa xác minh", "Unverified"),
            l.pick(
                "Chưa được xác minh trong bản này. Nhãn vẫn còn cho tới khi fixture chứng minh.",
                "Not verified in this build. The label stays until a fixture proves it.",
            ),
        ),
        (
            CapabilityState::Unavailable("DRM is refused by policy"),
            l.pick("Không hỗ trợ", "Unavailable"),
            l.pick(
                "Không được hỗ trợ, và điều đó là có chủ đích.",
                "Not supported, and deliberately so.",
            ),
        ),
        (
            CapabilityState::Empty("No comments yet."),
            l.pick("Trống", "Empty"),
            l.pick(
                "Đơn giản là không có gì ở đây. Khác với bị chặn.",
                "There is simply nothing here. This is different from gated.",
            ),
        ),
    ];

    for (state, title, body) in panels {
        widgets::capability_panel(ui, theme, l, state, title, body);
        ui.add_space(theme.space.s2);
    }

    ui.add_space(theme.space.s2);
    widgets::empty_state(
        ui,
        theme,
        l.pick("Chưa có bình luận", "No comments yet"),
        l.pick(
            "Minh hoạ trung tính thân thiện, không phải ổ khoá và không phải spinner.",
            "A friendly neutral illustration, not a lock and not a spinner.",
        ),
    );
}

fn keyboard(ui: &mut Ui, theme: &Theme, l: Language) {
    widgets::section_title(ui, theme, l.pick("Bàn phím và focus", "Keyboard and focus"));
    widgets::hint(
        ui,
        theme,
        l.pick(
            "Tab và Shift+Tab đi qua mọi control. Enter hoặc Space kích hoạt. Vòng 2 px là accent/secondary ở offset 2 px.",
            "Tab and Shift+Tab move through every control. Enter or Space activates. \
             The 2 px ring is accent/secondary at a 2 px offset.",
        ),
    );
    ui.add_space(theme.space.s2);

    egui::Grid::new("keyboard-map")
        .num_columns(2)
        .spacing(Vec2::new(24.0, 6.0))
        .show(ui, |ui| {
            for (keys, action) in [
                (
                    "Tab / Shift+Tab",
                    l.pick("control tiếp theo / trước đó", "next / previous control"),
                ),
                (
                    "Enter / Space",
                    l.pick(
                        "kích hoạt control đang focus",
                        "activate the focused control",
                    ),
                ),
                ("J / ↓", l.pick("mục feed tiếp theo", "next feed item")),
                ("K / ↑", l.pick("mục feed trước đó", "previous feed item")),
                (
                    "Alt+← / Alt+→",
                    l.pick("route lùi / tiến", "route back / forward"),
                ),
                ("G", l.pick("thư viện token", "token gallery")),
                ("Ctrl+K", l.pick("route tìm kiếm", "search route")),
                (
                    "Esc",
                    l.pick("đóng lớp trên cùng", "close the topmost layer"),
                ),
            ] {
                ui.horizontal(|ui| {
                    for key in keys.split(" / ") {
                        widgets::keycap(ui, theme, key.trim());
                    }
                });
                ui.label(
                    RichText::new(action)
                        .font(crate::theme::font(theme.type_.body))
                        .color(theme.colours.text_secondary),
                );
                ui.end_row();
            }
        });

    ui.add_space(theme.space.s3);
    ui.horizontal(|ui| {
        let response = widgets::button(ui, theme, l.pick("Nút có thể focus", "Focusable button"));
        response.on_hover_text(l.pick(
            "Tab tới tôi; vòng focus dùng cùng token với shell",
            "Tab to me; the ring is the same token as the shell",
        ));
        let response =
            widgets::toolbar_button(ui, theme, l.pick("Một control khác", "Another control"));
        response.on_hover_text(l.pick(
            "Mọi control đều nằm trong thứ tự tab",
            "Every control is in the tab order",
        ));
    });
}
