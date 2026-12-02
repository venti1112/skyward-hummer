//! HTML pages: litehtml lays them out on the UI's typefaces, and the page
//! is drawn onto the UI's canvas a viewport at a time. The C++ engine is
//! built from `third_party/litehtml` and answers every drawing and font
//! question through the callbacks below, which reach the canvas, the
//! typefaces and the images downloaded for the page.

use crate::canvas::Canvas;
use crate::color::Rgba;
use crate::font::{Face, Fonts};
use ab_glyph::{Font as _, ScaleFont as _};
use std::collections::HashMap;
use skyward_net::web::resolve;
use std::ffi::{c_char, c_int, c_void, CStr, CString};

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct SkyColor {
    r: u8,
    g: u8,
    b: u8,
    a: u8,
}

impl From<SkyColor> for Rgba {
    fn from(c: SkyColor) -> Rgba {
        Rgba { r: c.r, g: c.g, b: c.b, a: c.a }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct SkyRect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct SkyRadius {
    tl_x: f32,
    tl_y: f32,
    tr_x: f32,
    tr_y: f32,
    br_x: f32,
    br_y: f32,
    bl_x: f32,
    bl_y: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct SkyLayer {
    border_box: SkyRect,
    clip_box: SkyRect,
    origin_box: SkyRect,
    radius: SkyRadius,
    repeat: c_int,
    is_root: c_int,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct SkyBorder {
    width: f32,
    style: c_int,
    color: SkyColor,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct SkyBorders {
    left: SkyBorder,
    top: SkyBorder,
    right: SkyBorder,
    bottom: SkyBorder,
    radius: SkyRadius,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct SkyStop {
    offset: f32,
    color: SkyColor,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct SkyLinear {
    stops: *const SkyStop,
    count: c_int,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct SkyRadial {
    stops: *const SkyStop,
    count: c_int,
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct SkyConic {
    stops: *const SkyStop,
    count: c_int,
    cx: f32,
    cy: f32,
    angle: f32,
    radius: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct SkyFontDesc {
    family: *const c_char,
    size: f32,
    style: c_int,
    weight: c_int,
    decoration: c_int,
    decoration_color: SkyColor,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct SkyMetrics {
    ascent: f32,
    descent: f32,
    height: f32,
    x_height: f32,
    ch_width: f32,
    sub_shift: f32,
    super_shift: f32,
    draw_spaces: c_int,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct SkyListMarker {
    image: *const c_char,
    baseurl: *const c_char,
    kind: c_int,
    color: SkyColor,
    pos: SkyRect,
    index: c_int,
    font: *mut c_void,
}

#[repr(C)]
struct SkyCbs {
    create_font: Option<unsafe extern "C" fn(*mut c_void, *const SkyFontDesc, *mut SkyMetrics) -> *mut c_void>,
    delete_font: Option<unsafe extern "C" fn(*mut c_void, *mut c_void)>,
    text_width: Option<unsafe extern "C" fn(*mut c_void, *const c_char, *mut c_void) -> f32>,
    draw_text: Option<
        unsafe extern "C" fn(*mut c_void, *mut c_void, *const c_char, *mut c_void, SkyColor, SkyRect, *const SkyRect, c_int),
    >,
    pt_to_px: Option<unsafe extern "C" fn(*mut c_void, f32) -> f32>,
    default_font_size: Option<unsafe extern "C" fn(*mut c_void) -> f32>,
    default_font_name: Option<unsafe extern "C" fn(*mut c_void) -> *const c_char>,
    draw_list_marker:
        Option<unsafe extern "C" fn(*mut c_void, *mut c_void, *const SkyListMarker, *const SkyRect, c_int)>,
    load_image: Option<unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char)>,
    image_size: Option<unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, *mut f32, *mut f32)>,
    draw_image: Option<
        unsafe extern "C" fn(*mut c_void, *mut c_void, *const SkyLayer, *const c_char, *const c_char, *const SkyRect, c_int),
    >,
    draw_solid_fill:
        Option<unsafe extern "C" fn(*mut c_void, *mut c_void, *const SkyLayer, SkyColor, *const SkyRect, c_int)>,
    draw_linear_gradient:
        Option<unsafe extern "C" fn(*mut c_void, *mut c_void, *const SkyLayer, *const SkyLinear, *const SkyRect, c_int)>,
    draw_radial_gradient:
        Option<unsafe extern "C" fn(*mut c_void, *mut c_void, *const SkyLayer, *const SkyRadial, *const SkyRect, c_int)>,
    draw_conic_gradient:
        Option<unsafe extern "C" fn(*mut c_void, *mut c_void, *const SkyLayer, *const SkyConic, *const SkyRect, c_int)>,
    draw_borders:
        Option<unsafe extern "C" fn(*mut c_void, *mut c_void, *const SkyBorders, SkyRect, c_int, *const SkyRect, c_int)>,
    draw_combobox_marker:
        Option<unsafe extern "C" fn(*mut c_void, *mut c_void, SkyRect, SkyColor, *const SkyRect, c_int)>,
    draw_checkbox_marker:
        Option<unsafe extern "C" fn(*mut c_void, *mut c_void, SkyRect, SkyColor, *const SkyRect, c_int)>,
    import_css:
        Option<unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, *mut *mut c_char, *mut *mut c_char)>,
    transform_text: Option<unsafe extern "C" fn(*mut c_void, *const c_char, c_int) -> *mut c_char>,
    anchor_click: Option<unsafe extern "C" fn(*mut c_void, *const c_char)>,
}

unsafe extern "C" {
    fn sky_container_new(cbs: *const SkyCbs, user: *mut c_void) -> *mut c_void;
    fn sky_container_free(container: *mut c_void);
    fn sky_container_set_viewport(container: *mut c_void, width: f32, height: f32, scale: f32);
    fn sky_container_caption(container: *mut c_void) -> *const c_char;
    fn sky_container_base(container: *mut c_void) -> *const c_char;
    fn sky_doc_create(container: *mut c_void, html: *const c_char, len: usize) -> *mut c_void;
    fn sky_doc_render(doc: *mut c_void, width: f32);
    fn sky_doc_height(doc: *mut c_void) -> f32;
    fn sky_doc_draw(doc: *mut c_void, hdc: *mut c_void, offset_x: f32, offset_y: f32, clip_w: f32, clip_h: f32);
    fn sky_doc_mouse(doc: *mut c_void, phase: c_int, x: f32, y: f32, client_x: f32, client_y: f32);
    fn sky_doc_link_at(doc: *mut c_void, x: f32, y: f32, out: *mut c_char, cap: c_int) -> c_int;
    fn sky_doc_free(doc: *mut c_void);
}

/// Free a string the engine was handed, which was made by `CString`.
///
/// # Safety
/// `text` is a string `CString::into_raw` made, or null, and is freed once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sky_string_free(text: *mut c_char) {
    if !text.is_null() {
        drop(unsafe { CString::from_raw(text) });
    }
}

static CBS: SkyCbs = SkyCbs {
    create_font: Some(font_created),
    delete_font: Some(font_deleted),
    text_width: Some(text_measured),
    draw_text: Some(text_drawn),
    pt_to_px: Some(pt_in_pixels),
    default_font_size: Some(default_size),
    default_font_name: Some(default_name),
    draw_list_marker: Some(marker_drawn),
    load_image: Some(image_asked_for),
    image_size: Some(image_measured),
    draw_image: Some(image_drawn),
    draw_solid_fill: Some(solid_fill_drawn),
    draw_linear_gradient: Some(linear_gradient_drawn),
    draw_radial_gradient: Some(radial_gradient_drawn),
    draw_conic_gradient: Some(conic_gradient_drawn),
    draw_borders: Some(borders_drawn),
    draw_combobox_marker: Some(combobox_marker_drawn),
    draw_checkbox_marker: Some(checkbox_marker_drawn),
    import_css: Some(css_imported),
    transform_text: Some(text_transformed),
    anchor_click: Some(anchor_clicked),
};

/// An image the page draws, as straight-alpha RGBA8.
#[derive(Clone)]
pub struct Image {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

impl Image {
    pub fn from_png(bytes: &[u8]) -> Option<Image> {
        let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
        decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let mut reader = decoder.read_info().ok()?;
        let mut buf = vec![0; reader.output_buffer_size()];
        let info = reader.next_frame(&mut buf).ok()?;
        let (w, h) = (info.width, info.height);
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        match info.color_type {
            png::ColorType::Rgba => rgba = buf[..info.buffer_size()].to_vec(),
            png::ColorType::Rgb => {
                for px in buf[..info.buffer_size()].as_chunks::<3>().0 {
                    rgba.extend_from_slice(&[px[0], px[1], px[2], 255]);
                }
            }
            png::ColorType::Grayscale => {
                for &g in &buf[..info.buffer_size()] {
                    rgba.extend_from_slice(&[g, g, g, 255]);
                }
            }
            png::ColorType::GrayscaleAlpha => {
                for px in buf[..info.buffer_size()].as_chunks::<2>().0 {
                    rgba.extend_from_slice(&[px[0], px[0], px[0], px[1]]);
                }
            }
            png::ColorType::Indexed => return None,
        }
        Some(Image { w, h, rgba })
    }

    pub fn from_jpeg(bytes: &[u8]) -> Option<Image> {
        use zune_jpeg::zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};
        let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGBA);
        let mut decoder = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(bytes), options);
        let rgba = decoder.decode().ok()?;
        let info = decoder.info()?;
        let (w, h) = (u32::from(info.width), u32::from(info.height));
        (rgba.len() == (w * h * 4) as usize).then_some(Image { w, h, rgba })
    }

    pub fn from_gif(bytes: &[u8]) -> Option<Image> {
        let mut options = gif::DecodeOptions::new();
        options.set_color_output(gif::ColorOutput::RGBA);
        let mut decoder = options.read_info(bytes).ok()?;
        let frame = decoder.read_next_frame().ok()??;
        let (w, h) = (u32::from(frame.width), u32::from(frame.height));
        (frame.buffer.len() == (w * h * 4) as usize).then(|| Image { w, h, rgba: frame.buffer.to_vec() })
    }

    /// The image `bytes` hold, whichever of the kinds the recovery decodes.
    pub fn decode(bytes: &[u8]) -> Option<Image> {
        if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            return Image::from_png(bytes);
        }
        if bytes.starts_with(&[0xff, 0xd8]) {
            return Image::from_jpeg(bytes);
        }
        if bytes.starts_with(b"GIF8") {
            return Image::from_gif(bytes);
        }
        None
    }
}

/// A font as litehtml holds it: the face the UI sets the text in and the
/// size the page asked for.
struct Font {
    kind: u8,
    size: f32,
    ascent: f32,
    decoration: c_int,
    decoration_color: Rgba,
}

/// What the callbacks answer from: the typefaces, the page's address, and
/// what was downloaded for it.
struct Host {
    fonts: *const Fonts,
    /// The address links and relative sources resolve against.
    base: String,
    images: HashMap<String, Image>,
    css: HashMap<String, String>,
}

impl Host {
    fn face(&self, kind: u8) -> &Face {
        let fonts = unsafe { &*self.fonts };
        match kind {
            2 => &fonts.strong,
            1 => &fonts.badge,
            _ => &fonts.body,
        }
    }
}

/// The drawing of one viewport: the canvas the document paints into, how
/// many device pixels a CSS pixel is, and where the viewport's top-left
/// corner lies on it.
struct Hdc<'a> {
    canvas: &'a mut Canvas,
    scale: f32,
    ox: f32,
    oy: f32,
}

/// A laid-out HTML page, drawn a viewport at a time.
pub struct Page {
    doc: *mut c_void,
    container: *mut c_void,
    host: Box<Host>,
    /// The layout width in CSS pixels.
    pub width: f32,
    /// The page's height in CSS pixels.
    pub height: f32,
    /// How many device pixels a CSS pixel is.
    pub scale: f32,
    /// What the page's `<title>` says.
    pub title: String,
    /// The address the page was fetched from.
    pub url: String,
}

impl Page {
    /// Lay out `html`, fetched from `url`, in a viewport `width` CSS pixels
    /// wide and `height` tall, drawn `scale` device pixels to the CSS pixel.
    /// `css` and `images` hold what was downloaded for the page, keyed by
    /// absolute address.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        html: &str,
        url: &str,
        width: f32,
        height: f32,
        scale: f32,
        fonts: &Fonts,
        css: HashMap<String, String>,
        images: HashMap<String, Image>,
    ) -> Option<Page> {
        let host = Box::new(Host { fonts, base: url.to_string(), images, css });
        let container = unsafe { sky_container_new(&CBS, host.as_ref() as *const Host as *mut c_void) };
        if container.is_null() {
            return None;
        }
        unsafe { sky_container_set_viewport(container, width, height, scale) };
        let doc = unsafe { sky_doc_create(container, html.as_ptr().cast(), html.len()) };
        if doc.is_null() {
            unsafe { sky_container_free(container) };
            return None;
        }
        // What `<base>` gave resolves the images and stylesheets the
        // layout goes on to ask for.
        let base = unsafe { CStr::from_ptr(sky_container_base(container)) }.to_string_lossy().into_owned();
        let mut host = host;
        if !base.is_empty() {
            host.base = resolve(url, &base);
        }
        unsafe { sky_doc_render(doc, width) };
        let page_height = unsafe { sky_doc_height(doc) }.max(1.0);
        let title = unsafe { CStr::from_ptr(sky_container_caption(container)) }.to_string_lossy().into_owned();
        Some(Page { doc, container, host, width, height: page_height, scale, title, url: url.to_string() })
    }

    /// Draw the part of the page `scroll` CSS pixels down into `at`, a rect
    /// in the canvas's own pixels.
    pub fn draw(&self, canvas: &mut Canvas, at: crate::geom::Rect, scroll: f32) {
        let w = at.w.max(0.0).round() as u32;
        let h = at.h.max(0.0).round() as u32;
        if w == 0 || h == 0 {
            return;
        }
        let mut view = Canvas::new(w, h);
        {
            let mut hdc = Hdc { canvas: &mut view, scale: self.scale, ox: 0.0, oy: 0.0 };
            unsafe {
                sky_doc_draw(
                    self.doc,
                    (&mut hdc as *mut Hdc).cast(),
                    0.0,
                    -scroll,
                    w as f32 / self.scale,
                    h as f32 / self.scale,
                );
            }
        }
        canvas.lay(&view, at.x.round() as i32, at.y.round() as i32, 1.0);
    }

    /// The link at a point in the viewport, `scroll` CSS pixels down: its
    /// absolute address.
    pub fn link_at(&self, x: f32, y: f32, scroll: f32) -> Option<String> {
        let mut buf = [0 as c_char; 2048];
        unsafe {
            sky_doc_mouse(self.doc, 2, x, y + scroll, x, y);
            let n = sky_doc_link_at(self.doc, x, y + scroll, buf.as_mut_ptr(), buf.len() as c_int);
            if n < 0 {
                return None;
            }
        }
        Some(resolve(&self.host.base, &cstr(&buf)))
    }

    /// The absolute address `src` names, resolved as a source of this page.
    pub fn resolve_src(&self, src: &str, baseurl: &str) -> String {
        let base = if baseurl.is_empty() { &self.host.base } else { baseurl };
        resolve(base, src)
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        unsafe {
            if !self.doc.is_null() {
                sky_doc_free(self.doc);
            }
            if !self.container.is_null() {
                sky_container_free(self.container);
            }
        }
    }
}

fn cstr(buf: &[c_char]) -> String {
    unsafe { CStr::from_ptr(buf.as_ptr()) }.to_string_lossy().into_owned()
}

unsafe fn host<'a>(user: *mut c_void) -> &'a Host {
    unsafe { &*(user as *const Host) }
}

unsafe fn hdc_at<'a>(hdc: *mut c_void) -> &'a mut Hdc<'a> {
    unsafe { &mut *(hdc as *mut Hdc) }
}

fn kind_of(weight: c_int) -> u8 {
    if weight >= 600 {
        2
    } else if weight >= 500 {
        1
    } else {
        0
    }
}

/// How far `text` advances in `face` at `size` CSS pixels.
fn advance(face: &Face, text: &str, size: f32) -> f32 {
    let scale = face.scale(size);
    let sf = face.font.as_scaled(scale);
    let mut width = 0.0;
    let mut previous = None;
    for ch in text.chars() {
        let (id, step) = face.glyph(ch, scale);
        if let Some(p) = previous {
            width += sf.kern(p, id);
        }
        width += step;
        previous = Some(id);
    }
    width
}

fn device(hdc: &Hdc, r: SkyRect) -> (f32, f32, f32, f32) {
    (r.x * hdc.scale + hdc.ox, r.y * hdc.scale + hdc.oy, r.w * hdc.scale, r.h * hdc.scale)
}

/// The roundness of a box, the least of its corners' x radii.
fn radius(r: &SkyRadius) -> f32 {
    r.tl_x.min(r.tr_x).min(r.br_x).min(r.bl_x).max(0.0)
}

fn paint(canvas: &mut Canvas, x: f32, y: f32, w: f32, h: f32, r: f32, color: Rgba) {
    if w <= 0.0 || h <= 0.0 || color.a == 0 {
        return;
    }
    if r > 0.25 {
        canvas.fill_round_rect(x, y, w, h, r, color);
        return;
    }
    if color.a == 255 {
        canvas.fill_rect(x, y, w, h, color);
        return;
    }
    let (x0, x1) = (x.floor() as i32, (x + w).ceil() as i32);
    let (y0, y1) = (y.floor() as i32, (y + h).ceil() as i32);
    for py in y0..y1 {
        for px in x0..x1 {
            canvas.blend(px, py, color, 1.0);
        }
    }
}

unsafe extern "C" fn font_created(user: *mut c_void, desc: *const SkyFontDesc, metrics: *mut SkyMetrics) -> *mut c_void {
    let host = unsafe { host(user) };
    let desc = unsafe { &*desc };
    let size = if desc.size.is_finite() && desc.size > 0.0 { desc.size.clamp(6.0, 256.0) } else { 16.0 };
    let kind = kind_of(desc.weight);
    let face = host.face(kind);
    let (top, bottom) = face.line(size);
    let ascent = -top;
    let descent = bottom;
    if !metrics.is_null() {
        unsafe {
            *metrics = SkyMetrics {
                ascent,
                descent,
                height: ascent + descent,
                x_height: size * 0.52,
                ch_width: advance(face, "0", size).max(1.0),
                sub_shift: size * 0.2,
                super_shift: size * 0.35,
                draw_spaces: 0,
            };
        }
    }
    let font = Font { kind, size, ascent, decoration: desc.decoration, decoration_color: desc.decoration_color.into() };
    Box::into_raw(Box::new(font)).cast()
}

unsafe extern "C" fn font_deleted(_user: *mut c_void, font: *mut c_void) {
    if !font.is_null() {
        drop(unsafe { Box::from_raw(font as *mut Font) });
    }
}

unsafe extern "C" fn text_measured(user: *mut c_void, text: *const c_char, font: *mut c_void) -> f32 {
    if text.is_null() || font.is_null() {
        return 0.0;
    }
    let host = unsafe { host(user) };
    let font = unsafe { &*(font as *const Font) };
    let text = unsafe { CStr::from_ptr(text) }.to_string_lossy();
    advance(host.face(font.kind), &text, font.size)
}

unsafe extern "C" fn text_drawn(
    user: *mut c_void,
    hdc: *mut c_void,
    text: *const c_char,
    font: *mut c_void,
    color: SkyColor,
    pos: SkyRect,
    _clips: *const SkyRect,
    _nclips: c_int,
) {
    if text.is_null() || font.is_null() || hdc.is_null() {
        return;
    }
    let host = unsafe { host(user) };
    let hdc = unsafe { hdc_at(hdc) };
    let font = unsafe { &*(font as *const Font) };
    let text = unsafe { CStr::from_ptr(text) }.to_string_lossy();
    let color: Rgba = color.into();
    if color.a == 0 || text.is_empty() {
        return;
    }
    let face = host.face(font.kind);
    let x = pos.x * hdc.scale + hdc.ox;
    let baseline = (pos.y + font.ascent) * hdc.scale + hdc.oy;
    let em = font.size * hdc.scale;
    hdc.canvas.text(face, &text, x, baseline, em, color, None);
    // The lines a text is decorated with, drawn across its box.
    let decoration = font.decoration;
    if decoration != 0 {
        let ink = font.decoration_color;
        let (left, right) = (x, x + pos.w * hdc.scale);
        let line = (em / 14.0).max(1.0);
        if decoration & 0x01 != 0 {
            let y = baseline + em * 0.12;
            hdc.canvas.fill_rect(left, y, right - left, line, ink);
        }
        if decoration & 0x02 != 0 {
            let y = baseline - font.ascent * hdc.scale;
            hdc.canvas.fill_rect(left, y, right - left, line, ink);
        }
        if decoration & 0x04 != 0 {
            let y = baseline - em * 0.3;
            hdc.canvas.fill_rect(left, y, right - left, line, ink);
        }
    }
}

unsafe extern "C" fn pt_in_pixels(_user: *mut c_void, pt: f32) -> f32 {
    pt * 96.0 / 72.0
}

unsafe extern "C" fn default_size(_user: *mut c_void) -> f32 {
    16.0
}

unsafe extern "C" fn default_name(_user: *mut c_void) -> *const c_char {
    c"sans-serif".as_ptr()
}

unsafe extern "C" fn marker_drawn(
    user: *mut c_void,
    hdc: *mut c_void,
    marker: *const SkyListMarker,
    _clips: *const SkyRect,
    _nclips: c_int,
) {
    if marker.is_null() || hdc.is_null() {
        return;
    }
    let host = unsafe { host(user) };
    let hdc = unsafe { hdc_at(hdc) };
    let marker = unsafe { &*marker };
    let color: Rgba = marker.color.into();
    let (x, y, w, h) = device(hdc, marker.pos);
    if w <= 0.0 || h <= 0.0 || color.a == 0 {
        return;
    }
    let (cx, cy, r) = (x + w / 2.0, y + h / 2.0, w.min(h) / 2.0);
    match marker.kind {
        0 => {}
        1 => hdc.canvas.stroke_circle(cx, cy, r * 0.8, (r * 0.25).max(1.0), color),
        2 => hdc.canvas.fill_circle(cx, cy, r * 0.45, color),
        3 => hdc.canvas.fill_rect(cx - r * 0.45, cy - r * 0.45, r * 0.9, r * 0.9, color),
        _ => {
            if marker.font.is_null() {
                hdc.canvas.fill_circle(cx, cy, r * 0.45, color);
                return;
            }
            let font = unsafe { &*(marker.font as *const Font) };
            let text = format!("{}.", marker.index);
            let baseline = cy + font.ascent * hdc.scale / 2.0;
            hdc.canvas.text(host.face(font.kind), &text, x, baseline, font.size * hdc.scale, color, None);
        }
    }
}

unsafe extern "C" fn image_asked_for(_user: *mut c_void, _src: *const c_char, _baseurl: *const c_char) {}

unsafe extern "C" fn image_measured(
    user: *mut c_void,
    src: *const c_char,
    baseurl: *const c_char,
    width: *mut f32,
    height: *mut f32,
) {
    let host = unsafe { host(user) };
    let src = if src.is_null() { String::new() } else { unsafe { CStr::from_ptr(src) }.to_string_lossy().into_owned() };
    let baseurl =
        if baseurl.is_null() { String::new() } else { unsafe { CStr::from_ptr(baseurl) }.to_string_lossy().into_owned() };
    let url = resolve(if baseurl.is_empty() { &host.base } else { &baseurl }, &src);
    let (w, h) = host.images.get(&url).map_or((0.0, 0.0), |img| (img.w as f32, img.h as f32));
    if !width.is_null() {
        unsafe { *width = w };
    }
    if !height.is_null() {
        unsafe { *height = h };
    }
}

unsafe extern "C" fn image_drawn(
    user: *mut c_void,
    hdc: *mut c_void,
    layer: *const SkyLayer,
    url: *const c_char,
    baseurl: *const c_char,
    _clips: *const SkyRect,
    _nclips: c_int,
) {
    if layer.is_null() || hdc.is_null() || url.is_null() {
        return;
    }
    let host = unsafe { host(user) };
    let hdc = unsafe { hdc_at(hdc) };
    let layer = unsafe { &*layer };
    let url = unsafe { CStr::from_ptr(url) }.to_string_lossy();
    if url.is_empty() {
        return;
    }
    let baseurl =
        if baseurl.is_null() { String::new() } else { unsafe { CStr::from_ptr(baseurl) }.to_string_lossy().into_owned() };
    let resolved = resolve(if baseurl.is_empty() { &host.base } else { &baseurl }, &url);
    let Some(image) = host.images.get(&resolved) else { return };
    let (ox, oy, ow, oh) = device(hdc, layer.origin_box);
    if ow <= 0.0 || oh <= 0.0 {
        return;
    }
    let (bx, by, bw, bh) = device(hdc, layer.border_box);
    let (cx, cy, cw, ch) = device(hdc, layer.clip_box);
    // What the background may paint over: the border box, and inside it
    // the clip box when the page gave one.
    let area = if cw > 0.0 && ch > 0.0 {
        let x0 = bx.max(cx);
        let y0 = by.max(cy);
        let x1 = (bx + bw).min(cx + cw);
        let y1 = (by + bh).min(cy + ch);
        (x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
    } else {
        (bx, by, bw, bh)
    };
    let (x0, y0, w, h) = area;
    match layer.repeat {
        // no-repeat: once, at its origin.
        3 => blit(hdc.canvas, image, ox, oy, ow, oh, area),
        // repeat-x: a row of tiles along the top of it.
        1 => {
            let mut x = ox;
            while x < x0 + w {
                blit(hdc.canvas, image, x, oy, ow, oh, area);
                x += ow;
            }
        }
        // repeat-y: a column of tiles down its left.
        2 => {
            let mut y = oy;
            while y < y0 + h {
                blit(hdc.canvas, image, ox, y, ow, oh, area);
                y += oh;
            }
        }
        // repeat: tiles both ways.
        _ => {
            if w <= 0.0 || h <= 0.0 {
                return;
            }
            let mut y = oy;
            while y < y0 + h {
                let mut x = ox;
                while x < x0 + w {
                    blit(hdc.canvas, image, x, y, ow, oh, area);
                    x += ow;
                }
                y += oh;
            }
        }
    }
}

fn blit(canvas: &mut Canvas, image: &Image, x: f32, y: f32, w: f32, h: f32, clip: (f32, f32, f32, f32)) {
    if w <= 0.0 || h <= 0.0 || image.w == 0 || image.h == 0 {
        return;
    }
    let x0 = x.max(clip.0).floor() as i32;
    let y0 = y.max(clip.1).floor() as i32;
    let x1 = (x + w).min(clip.0 + clip.2).ceil() as i32;
    let y1 = (y + h).min(clip.1 + clip.3).ceil() as i32;
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let sx = image.w as f32 / w;
    let sy = image.h as f32 / h;
    for py in y0..y1 {
        let iy = (((py as f32 + 0.5 - y) * sy) as i32).clamp(0, image.h as i32 - 1) as u32;
        for px in x0..x1 {
            let ix = (((px as f32 + 0.5 - x) * sx) as i32).clamp(0, image.w as i32 - 1) as u32;
            let at = ((iy * image.w + ix) * 4) as usize;
            let texel = &image.rgba[at..at + 4];
            canvas.blend(px, py, Rgba { r: texel[0], g: texel[1], b: texel[2], a: texel[3] }, 1.0);
        }
    }
}

unsafe extern "C" fn solid_fill_drawn(
    _user: *mut c_void,
    hdc: *mut c_void,
    layer: *const SkyLayer,
    color: SkyColor,
    _clips: *const SkyRect,
    _nclips: c_int,
) {
    if hdc.is_null() || layer.is_null() {
        return;
    }
    let hdc = unsafe { hdc_at(hdc) };
    let layer = unsafe { &*layer };
    let (x, y, w, h) = device(hdc, layer.border_box);
    paint(hdc.canvas, x, y, w, h, radius(&layer.radius) * hdc.scale, color.into());
}

fn stops_of(stops: *const SkyStop, count: c_int) -> Vec<(f32, Rgba)> {
    if stops.is_null() || count <= 0 {
        return Vec::new();
    }
    let stops = unsafe { std::slice::from_raw_parts(stops, count as usize) };
    let mut out: Vec<(f32, Rgba)> = stops.iter().map(|s| (s.offset, s.color.into())).collect();
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out
}

fn stop_color(stops: &[(f32, Rgba)], t: f32) -> Rgba {
    if stops.is_empty() {
        return Rgba { r: 0, g: 0, b: 0, a: 0 };
    }
    if t <= stops[0].0 {
        return stops[0].1;
    }
    for pair in stops.windows(2) {
        let ((o0, c0), (o1, c1)) = (pair[0], pair[1]);
        if t <= o1 {
            let k = if o1 > o0 { (t - o0) / (o1 - o0) } else { 1.0 };
            let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * k).round() as u8;
            return Rgba {
                r: mix(c0.r, c1.r),
                g: mix(c0.g, c1.g),
                b: mix(c0.b, c1.b),
                a: mix(c0.a, c1.a),
            };
        }
    }
    stops[stops.len() - 1].1
}

unsafe extern "C" fn linear_gradient_drawn(
    _user: *mut c_void,
    hdc: *mut c_void,
    layer: *const SkyLayer,
    gradient: *const SkyLinear,
    _clips: *const SkyRect,
    _nclips: c_int,
) {
    if hdc.is_null() || layer.is_null() || gradient.is_null() {
        return;
    }
    let hdc = unsafe { hdc_at(hdc) };
    let layer = unsafe { &*layer };
    let gradient = unsafe { &*gradient };
    let stops = stops_of(gradient.stops, gradient.count);
    if stops.is_empty() {
        return;
    }
    let (x, y, w, h) = device(hdc, layer.border_box);
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let (sx, sy) = (gradient.x0 * hdc.scale + hdc.ox, gradient.y0 * hdc.scale + hdc.oy);
    let (ex, ey) = (gradient.x1 * hdc.scale + hdc.ox, gradient.y1 * hdc.scale + hdc.oy);
    let (dx, dy) = (ex - sx, ey - sy);
    let len2 = (dx * dx + dy * dy).max(0.001);
    let (x0, x1) = (x.floor() as i32, (x + w).ceil() as i32);
    let (y0, y1) = (y.floor() as i32, (y + h).ceil() as i32);
    for py in y0..y1 {
        for px in x0..x1 {
            let (fx, fy) = (px as f32 + 0.5 - sx, py as f32 + 0.5 - sy);
            let t = ((fx * dx + fy * dy) / len2).clamp(0.0, 1.0);
            let color = stop_color(&stops, t);
            if color.a > 0 {
                hdc.canvas.blend(px, py, color, 1.0);
            }
        }
    }
}

unsafe extern "C" fn radial_gradient_drawn(
    _user: *mut c_void,
    hdc: *mut c_void,
    layer: *const SkyLayer,
    gradient: *const SkyRadial,
    _clips: *const SkyRect,
    _nclips: c_int,
) {
    if hdc.is_null() || layer.is_null() || gradient.is_null() {
        return;
    }
    let hdc = unsafe { hdc_at(hdc) };
    let layer = unsafe { &*layer };
    let gradient = unsafe { &*gradient };
    let stops = stops_of(gradient.stops, gradient.count);
    if stops.is_empty() {
        return;
    }
    let (x, y, w, h) = device(hdc, layer.border_box);
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let cx = gradient.cx * hdc.scale + hdc.ox;
    let cy = gradient.cy * hdc.scale + hdc.oy;
    let rx = (gradient.rx * hdc.scale).max(0.5);
    let ry = (gradient.ry * hdc.scale).max(0.5);
    let (x0, x1) = (x.floor() as i32, (x + w).ceil() as i32);
    let (y0, y1) = (y.floor() as i32, (y + h).ceil() as i32);
    for py in y0..y1 {
        for px in x0..x1 {
            let (fx, fy) = ((px as f32 + 0.5 - cx) / rx, (py as f32 + 0.5 - cy) / ry);
            let t = (fx * fx + fy * fy).sqrt().clamp(0.0, 1.0);
            let color = stop_color(&stops, t);
            if color.a > 0 {
                hdc.canvas.blend(px, py, color, 1.0);
            }
        }
    }
}

unsafe extern "C" fn conic_gradient_drawn(
    _user: *mut c_void,
    hdc: *mut c_void,
    layer: *const SkyLayer,
    gradient: *const SkyConic,
    _clips: *const SkyRect,
    _nclips: c_int,
) {
    let stops = if gradient.is_null() { Vec::new() } else { stops_of(unsafe { &*gradient }.stops, unsafe { &*gradient }.count) };
    let color = stops.first().map_or(Rgba { r: 0, g: 0, b: 0, a: 0 }, |s| s.1);
    unsafe {
        solid_fill_drawn(std::ptr::null_mut(), hdc, layer, SkyColor { r: color.r, g: color.g, b: color.b, a: color.a }, std::ptr::null(), 0);
    }
}

unsafe extern "C" fn borders_drawn(
    _user: *mut c_void,
    hdc: *mut c_void,
    borders: *const SkyBorders,
    draw_pos: SkyRect,
    _root: c_int,
    _clips: *const SkyRect,
    _nclips: c_int,
) {
    if hdc.is_null() || borders.is_null() {
        return;
    }
    let hdc = unsafe { hdc_at(hdc) };
    let borders = unsafe { &*borders };
    let (x, y, w, h) = device(hdc, draw_pos);
    let width = |b: &SkyBorder| if b.style <= 1 { 0.0 } else { (b.width * hdc.scale).max(0.0) };
    let (l, t, r, b) = (width(&borders.left), width(&borders.top), width(&borders.right), width(&borders.bottom));
    let same = borders.left.color.r == borders.top.color.r
        && borders.left.color.g == borders.top.color.g
        && borders.left.color.b == borders.top.color.b
        && borders.left.color.a == borders.top.color.a
        && l == t
        && t == r
        && r == b;
    let round = radius(&borders.radius) * hdc.scale;
    if same && l > 0.0 && round > 0.0 {
        let color: Rgba = borders.left.color.into();
        hdc.canvas.stroke_round_rect(x, y, w, h, round, l, color);
        return;
    }
    if l > 0.0 {
        paint(hdc.canvas, x, y, l, h, 0.0, borders.left.color.into());
    }
    if t > 0.0 {
        paint(hdc.canvas, x, y, w, t, 0.0, borders.top.color.into());
    }
    if r > 0.0 {
        paint(hdc.canvas, x + w - r, y, r, h, 0.0, borders.right.color.into());
    }
    if b > 0.0 {
        paint(hdc.canvas, x, y + h - b, w, b, 0.0, borders.bottom.color.into());
    }
}

unsafe extern "C" fn combobox_marker_drawn(
    _user: *mut c_void,
    hdc: *mut c_void,
    pos: SkyRect,
    color: SkyColor,
    _clips: *const SkyRect,
    _nclips: c_int,
) {
    if hdc.is_null() {
        return;
    }
    let hdc = unsafe { hdc_at(hdc) };
    let (x, y, w, h) = device(hdc, pos);
    let color: Rgba = color.into();
    let (cx, cy) = (x + w / 2.0, y + h / 2.0);
    let (hw, hh) = (w * 0.25, h * 0.12);
    hdc.canvas.fill_convex(&[(cx - hw, cy - hh), (cx + hw, cy - hh), (cx, cy + hh)], color);
}

unsafe extern "C" fn checkbox_marker_drawn(
    _user: *mut c_void,
    hdc: *mut c_void,
    pos: SkyRect,
    color: SkyColor,
    _clips: *const SkyRect,
    _nclips: c_int,
) {
    if hdc.is_null() {
        return;
    }
    let hdc = unsafe { hdc_at(hdc) };
    let (x, y, w, h) = device(hdc, pos);
    let color: Rgba = color.into();
    let t = (w.min(h) * 0.12).max(1.0);
    hdc.canvas.line(x + w * 0.2, y + h * 0.55, x + w * 0.42, y + h * 0.78, t, color);
    hdc.canvas.line(x + w * 0.42, y + h * 0.78, x + w * 0.82, y + h * 0.25, t, color);
}

unsafe extern "C" fn css_imported(
    user: *mut c_void,
    url: *const c_char,
    base: *const c_char,
    text: *mut *mut c_char,
    baseurl: *mut *mut c_char,
) {
    let host = unsafe { host(user) };
    let url = if url.is_null() { String::new() } else { unsafe { CStr::from_ptr(url) }.to_string_lossy().into_owned() };
    let base = if base.is_null() { String::new() } else { unsafe { CStr::from_ptr(base) }.to_string_lossy().into_owned() };
    let resolved = resolve(if base.is_empty() { &host.base } else { &base }, &url);
    if let Some(css) = host.css.get(&resolved) {
        if !text.is_null() {
            unsafe { *text = CString::new(css.as_str()).map(CString::into_raw).unwrap_or(std::ptr::null_mut()) };
        }
        if !baseurl.is_null() {
            unsafe { *baseurl = CString::new(resolved).map(CString::into_raw).unwrap_or(std::ptr::null_mut()) };
        }
    }
}

unsafe extern "C" fn text_transformed(_user: *mut c_void, text: *const c_char, transform: c_int) -> *mut c_char {
    if text.is_null() {
        return std::ptr::null_mut();
    }
    let text = unsafe { CStr::from_ptr(text) }.to_string_lossy();
    let out = match transform {
        1 => text
            .split_inclusive(char::is_whitespace)
            .map(|word| {
                let mut chars = word.chars();
                match chars.next() {
                    Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                    None => String::new(),
                }
            })
            .collect::<String>(),
        2 => text.to_uppercase(),
        3 => text.to_lowercase(),
        _ => return std::ptr::null_mut(),
    };
    CString::new(out).map(CString::into_raw).unwrap_or(std::ptr::null_mut())
}

unsafe extern "C" fn anchor_clicked(_user: *mut c_void, _url: *const c_char) {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas;
    use crate::font::bundled;

    fn page(html: &str) -> Page {
        let f = bundled();
        let fonts: &'static Fonts = Box::leak(Box::new(f));
        Page::new(html, "https://example.com/a/b", 400.0, 800.0, 2.0, fonts, HashMap::new(), HashMap::new())
            .expect("the page lays out")
    }

    #[test]
    fn a_page_is_laid_out_and_its_text_drawn() {
        canvas::watch_texts();
        let p = page("<html><body><h1>Hello</h1><p>world and all</p></body></html>");
        assert!(p.height > 20.0, "the page is as tall as its text: {}", p.height);
        let mut c = Canvas::filled(800, 600, Rgba::rgb(255, 255, 255));
        p.draw(&mut c, crate::geom::Rect::new(0.0, 0.0, 800.0, 600.0), 0.0);
        let watched = canvas::take_watched();
        assert!(watched.drawn.iter().any(|d| d.text.contains("Hello")), "the heading was drawn: {:?}", watched.drawn.len());
        assert!(c.data.as_chunks::<4>().0.iter().any(|px| px[0] < 200), "something was drawn");
    }

    #[test]
    fn a_page_is_drawn_as_it_is_styled() {
        let html = r#"<html><head><style>
            body { margin: 0; background: #ffffff; color: #112233; font-size: 16px; }
            .card { background: #ff0000; border: 4px solid #0000ff; padding: 8px; }
            h1 { color: #008000; }
        </style></head><body><div class="card">Red card</div><h1>Hello</h1><p>some text here</p></body></html>"#;
        let p = page(html);
        let mut c = Canvas::filled(800, 600, Rgba::rgb(255, 255, 255));
        p.draw(&mut c, crate::geom::Rect::new(0.0, 0.0, 800.0, 600.0), 0.0);
        let mut png = Vec::new();
        c.write_png(&mut png).unwrap();
        std::fs::write("/tmp/htmlpage.png", png).unwrap();
        let at = |x: u32, y: u32| { let i = ((y * 800 + x) * 4) as usize; [c.data[i], c.data[i + 1], c.data[i + 2]] };
        assert_eq!(at(100, 20), [255, 0, 0], "the card is red");
        assert_eq!(at(2, 2), [0, 0, 255], "the card's border is blue");
    }

    #[test]
    fn links_resolve_against_the_page_and_its_base() {
        assert_eq!(resolve("https://example.com/a/b", "c"), "https://example.com/a/c");
        assert_eq!(resolve("https://example.com/a/b", "/c"), "https://example.com/c");
        assert_eq!(resolve("https://example.com/a/b", "https://other.org/x"), "https://other.org/x");
        assert_eq!(resolve("https://example.com/a/b", "../x?q=1"), "https://example.com/x?q=1");
        assert_eq!(resolve("https://example.com/a/b", "#top"), "https://example.com/a/b#top");
        assert_eq!(resolve("https://example.com/a/b", "//cdn.org/i.png"), "https://cdn.org/i.png");
        assert_eq!(resolve("https://example.com/a/b", "data:image/png;base64,AA"), "data:image/png;base64,AA");
    }

    #[test]
    fn a_pages_own_base_resolves_what_it_names() {
        let p = page("<base href=\"/root/\"><p>hello</p>");
        assert_eq!(p.resolve_src("a.png", ""), "https://example.com/root/a.png");
        assert_eq!(p.resolve_src("b.css", "https://example.com/root/a.css"), "https://example.com/root/b.css");
    }

    #[test]
    fn a_link_is_found_where_it_lies() {
        let p = page("<a href=\"/next\">go on</a>");
        let link = p.link_at(10.0, 10.0, 0.0);
        assert_eq!(link.as_deref(), Some("https://example.com/next"));
    }

}
