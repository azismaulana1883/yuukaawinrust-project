//! topbar flyouts: drawing the flyouts.
//! (split out of fly.rs; shares its items through `super::*`).

mod pages;
use pages::*;
use super::*;

/// A raised rounded surface: a hairline edge (a soft shadow on the light style) around `base`.
pub(super) unsafe fn surface(dc: HDC, rc: RECT, base: u32, rad: i32) {
    let light = style().light();
    if light {
        fill(dc, RECT { top: rc.top + sc(1), bottom: rc.bottom + sc(2), ..rc }, mix(pal().bg, pal().dim, 0.16), rad);
    }
    fill(dc, rc, if light { mix(pal().bg, pal().line, 0.9) } else { mix(base, pal().text, 0.07) }, rad);
    fill(dc, RECT { left: rc.left + 1, top: rc.top + 1, right: rc.right - 1, bottom: rc.bottom - 1 }, base, rad - 2);
}

/// The hairline edge of a card: the light style draws a line, the dark one lifts the base a little.
pub(super) fn edge(base: u32) -> u32 {
    if style().light() { mix(pal().bg, pal().line, 0.9) } else { mix(base, pal().text, 0.07) }
}

/// A raised rounded surface with an explicit edge: the tiles of the quick panel turn their edge accent-coloured
/// when the switch is on.
pub(super) unsafe fn panel(dc: HDC, rc: RECT, base: u32, edge: u32, rad: i32) {
    if style().light() {
        fill(dc, RECT { top: rc.top + sc(1), bottom: rc.bottom + sc(2), ..rc }, mix(pal().bg, pal().dim, 0.16), rad);
    }
    fill(dc, rc, edge, rad);
    fill(dc, inset(rc, 1), base, (rad - 2).max(2));
}

pub(super) fn inset(rc: RECT, d: i32) -> RECT {
    RECT { left: rc.left + d, top: rc.top + d, right: rc.right - d, bottom: rc.bottom - d }
}

/// Fills a rounded rect with a semi-transparent ARGB colour through GDI+ (used for overlays and drag highlights).
pub(super) unsafe fn fill_alpha(dc: HDC, rc: RECT, argb: u32, rad: i32) {
    fill_outline_alpha(dc, rc, argb, 0, 0.0, rad);
}

/// Fills and/or outlines a rounded rect with semi-transparent ARGB colours through GDI+.
pub(super) unsafe fn fill_outline_alpha(dc: HDC, rc: RECT, fill_argb: u32, stroke_argb: u32, stroke_w: f32, rad: i32) {
    let rad = if style().square() { 0 } else { rad };
    let (w, h) = ((rc.right - rc.left) as f32, (rc.bottom - rc.top) as f32);
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let mut g: *mut GpGraphics = null_mut();
    if GdipCreateFromHDC(dc, &mut g) != 0 || g.is_null() {
        return;
    }
    GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
    GdipSetPixelOffsetMode(g, PixelOffsetModeHalf);
    let (x, y, d) = (rc.left as f32, rc.top as f32, (rad as f32).min(w).min(h).max(1.0));
    let mut path: *mut GpPath = null_mut();
    if GdipCreatePath(FillModeAlternate, &mut path) != 0 || path.is_null() {
        GdipDeleteGraphics(g);
        return;
    }
    GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
    GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
    GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
    GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
    GdipClosePathFigure(path);
    if fill_argb != 0 {
        let mut br: *mut GpSolidFill = null_mut();
        if GdipCreateSolidFill(fill_argb, &mut br) == 0 && !br.is_null() {
            GdipFillPath(g, br as *mut GpBrush, path);
            GdipDeleteBrush(br as *mut GpBrush);
        }
    }
    if stroke_argb != 0 && stroke_w > 0.0 {
        let mut pen: *mut GpPen = null_mut();
        if GdipCreatePen1(stroke_argb, stroke_w, UnitPixel, &mut pen) == 0 && !pen.is_null() {
            windows_sys::Win32::Graphics::GdiPlus::GdipDrawPath(g, pen, path);
            GdipDeletePen(pen);
        }
    }
    GdipDeletePath(path);
    GdipDeleteGraphics(g);
}

pub(super) unsafe fn paint(hw: HWND, k: Kind) {
    let _t = crate::liquid::Span::new("panel-frame");
    let mut ps: PAINTSTRUCT = zeroed();
    let wdc = BeginPaint(hw, &mut ps);
    let mut cr: RECT = zeroed();
    GetClientRect(hw, &mut cr);
    BUSY.set(false);
    // Keep the many antialiased GDI+ writes in a CPU-accessible DIB.
    let (bmp, bits) = if matches!(k, Kind::Start | Kind::Menu) || style().glass() { crate::mac::dib(wdc, cr.right, cr.bottom) } else { (CreateCompatibleBitmap(wdc, cr.right, cr.bottom), null_mut()) };
    let dc = CreateCompatibleDC(wdc);
    let old = SelectObject(dc, bmp);
    let _frame = style().glass().then(|| crate::liquid::frame(dc, bits, cr.right, cr.bottom));
    let _pb = crate::liquid::Span::new("  p-base");
    if style().glass() {
        crate::liquid::base(hw, bits, cr.right, cr.bottom, glass_radius(k), crate::liquid::Mat::Panel, false);
    } else {
        fill(dc, cr, if style().light() { mix(pal().bg, pal().dim, 0.3) } else { mix(pal().bg, pal().text, 0.12) }, sc(16));
        fill(dc, inset(cr, 1), pal().bg, sc(16));
    }
    if !style().glass() {
        winrust_common::style::backdrop(dc, inset(cr, 1), sc(100) as f32 / 100.0); // the style's pattern; glass has its own surface
    }
    drop(_pb);
    let _pc = crate::liquid::Span::new("  p-content");
    SetBkMode(dc, TRANSPARENT as i32);
    let (face, gface) = (wide(ui_face()), wide(winrust_common::style::icon_face()));
    let font = |f: &[u16], px: i32, wt: i32| CreateFontW(-sc(px), 0, 0, 0, wt, 0, 0, 0, 1, 0, 0, 5, 0, f.as_ptr());
    let (f_txt, f_small, f_glyph, f_title, f_big) = (font(&face, 13, 400), font(&face, 12, 400), font(&gface, 16, 400), font(&face, 15, 600), font(&face, 34, 600));
    let (f_semi, f_head, f_gs, f_label, f_tiny) = (font(&face, 13, 600), font(&face, 18, 700), font(&gface, 11, 400), font(&face, 12, 600), font(&face, 11, 400));
    let of = SelectObject(dc, f_txt);
    let (w, h) = size(k);
    // hover highlight that fades; the key is the element's position (flyout keys start at 1_000_000)

    let over = OVER.get();
    let hot = |a: Act| over == Some(a);
    match k {
        Kind::Quick if crate::mac() => mac_quick(dc, w, h, &hot, [f_txt, f_small, f_glyph, f_gs, f_semi]),
        Kind::Quick => paint_quick(dc, k, w, h, f_txt, f_small, f_glyph, f_semi, f_gs, f_tiny),
        Kind::Cal => paint_cal(dc, w, f_txt, f_small, f_glyph, f_title, f_semi, f_gs, f_label),
        Kind::Wifi => paint_wifi(dc, k, w, f_txt, f_small, f_glyph, f_title, f_semi, f_gs),
        Kind::Menu => paint_menu(dc, k, w, f_txt, f_small, f_glyph, f_title, f_semi, f_gs),
        Kind::Start if crate::mac() => mac_start(dc, w, h, &hot, [f_txt, f_small, f_glyph, f_gs, f_semi]),
        Kind::Start => paint_start(dc, k, w, h, f_txt, f_small, f_glyph, f_semi, f_title, f_label),
    }

    drop(_pc);
    if style().glass() {
        crate::liquid::present(hw, dc, bits, cr.right, cr.bottom);
    } else {
        BitBlt(wdc, 0, 0, cr.right, cr.bottom, dc, 0, 0, SRCCOPY);
    }
    SelectObject(dc, of);
    for f in [f_txt, f_small, f_glyph, f_title, f_big, f_semi, f_head, f_gs, f_label, f_tiny] {
        DeleteObject(f);
    }
    SelectObject(dc, old);
    DeleteObject(bmp);
    DeleteDC(dc);
    if BUSY.get() && !crate::static_ui() {
        SetTimer(hw, 2, 16, None); // next animation frame
    } else {
        KillTimer(hw, 2);
    }
    EndPaint(hw, &ps);
}
