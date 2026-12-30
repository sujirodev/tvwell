//! Drawing for the button on the bar and for the remote.
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
use windows::core::HSTRING;

pub struct Canvas<'a> {
    pub dc: HDC,
    pub pixels: &'a mut [[u8; 4]],
    pub width: i32,
    pub height: i32,
    pub dpi: i32,
}

pub struct Font<'a> {
    /// None for the icons.
    pub face: Option<&'a str>,
    /// At 100% scale.
    pub size: i32,
    pub weight: i32,
}

/// Answers WM_PAINT with what `draw` does, all at once.
pub fn paint(hwnd: HWND, draw: impl FnOnce(&mut Canvas)) {
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let window = BeginPaint(hwnd, &mut ps);
        let mut area = RECT::default();
        let _ = GetClientRect(hwnd, &mut area);
        on_bitmap(Some(window), area.right, area.bottom, GetDpiForWindow(hwnd) as i32, |canvas| {
            draw(canvas);
            let _ = BitBlt(window, 0, 0, area.right, area.bottom, Some(canvas.dc), 0, 0, SRCCOPY);
        });
        let _ = EndPaint(hwnd, &ps);
    }
}

pub fn on_bitmap(like: Option<HDC>, width: i32, height: i32, dpi: i32, draw: impl FnOnce(&mut Canvas)) {
    unsafe {
        let dc = CreateCompatibleDC(like);
        let mut bits = std::ptr::null_mut();
        if let Ok(bitmap) = CreateDIBSection(like, &bitmap_info(width, height), DIB_RGB_COLORS, &mut bits, None, 0) {
            let old = SelectObject(dc, bitmap.into());
            let pixels = std::slice::from_raw_parts_mut(bits.cast::<[u8; 4]>(), (width * height) as usize);
            draw(&mut Canvas { dc, pixels, width, height, dpi });
            SelectObject(dc, old);
            let _ = DeleteObject(bitmap.into());
        }
        let _ = DeleteDC(dc);
    }
}

impl Canvas<'_> {
    pub fn px(&self, v: i32) -> i32 {
        v * self.dpi / 96
    }

    pub fn fill(&mut self, color: u32) {
        let _ = unsafe { GdiFlush() }; // the pixels are touched directly
        self.pixels.fill(color.to_le_bytes());
    }

    /// A rectangle with round corners; half its side as the radius makes a circle.
    pub fn shape(&mut self, area: RECT, radius: i32, color: u32) {
        let _ = unsafe { GdiFlush() };
        let [b, g, r, _] = color.to_le_bytes();
        for y in area.top.max(0)..area.bottom.min(self.height) {
            for x in area.left.max(0)..area.right.min(self.width) {
                let cover = (0.5 - outline(x, y, &area, radius as f32)).clamp(0.0, 1.0);
                let pixel = &mut self.pixels[(y * self.width + x) as usize];
                for (channel, new) in pixel.iter_mut().zip([b, g, r]) {
                    *channel = (*channel as f32 + (new as f32 - *channel as f32) * cover).round() as u8;
                }
            }
        }
    }

    pub fn text(&mut self, text: &str, mut area: RECT, font: Font, color: u32, align: DRAW_TEXT_FORMAT) {
        if text.is_empty() {
            return; // Windows would read from where an empty Vec points: nowhere
        }
        let face = HSTRING::from(font.face.unwrap_or("Segoe MDL2 Assets"));
        unsafe {
            let font = CreateFontW(
                -self.px(font.size), 0, 0, 0, font.weight, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, &face,
            );
            let old = SelectObject(self.dc, font.into());
            SetBkMode(self.dc, TRANSPARENT);
            SetTextColor(self.dc, COLORREF(color.swap_bytes() >> 8)); // GDI wants BBGGRR
            let mut chars: Vec<u16> = text.encode_utf16().collect();
            DrawTextW(self.dc, &mut chars, &mut area, align | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS);
            SelectObject(self.dc, old);
            let _ = DeleteObject(font.into());
        }
    }

    pub fn icon(&mut self, icon: &str, area: RECT, size: i32, color: u32) {
        self.text(icon, area, Font { face: None, size, weight: 400 }, color, DT_CENTER);
    }

    /// The whole canvas becomes a well sunk into the bar, like MediaWell's.
    pub fn sink(&mut self, margin: i32, light: bool, square: bool, relief: u8) {
        let _ = unsafe { GdiFlush() };
        let scale = self.dpi as f32 / 96.0;
        let strength = [0.0, 1.0, 2.2][relief as usize];
        let (floor, shade, lip) = if light { (0.03, 0.12, 0.45) } else { (0.15, 0.35, 0.09) };
        let [floor, shade, lip] = [floor, shade, lip].map(|v: f32| (v * strength).min(1.0));
        let (side, end) = (self.px(margin), self.px(5));
        let well = RECT { left: side, top: end, right: self.width - side, bottom: self.height - end };
        let radius = if square { 0.0 } else { 8.0 * scale };
        for (i, pixel) in self.pixels.iter_mut().enumerate() {
            let (x, y) = (i as i32 % self.width, i as i32 / self.width);
            let edge = outline(x, y, &well, radius);
            let inside = (0.5 - edge).clamp(0.0, 1.0);
            let depth = (-outline(x, y - (2.0 * scale) as i32, &well, radius)).max(0.0) / (7.0 * scale);
            let shadow = inside * (floor + (1.0 - floor) * shade * (1.0 - depth).max(0.0).powi(2));
            let low = ((y - well.top) as f32 / (well.bottom - well.top) as f32).clamp(0.0, 1.0);
            let glow = (1.0 - (edge - 0.5).abs() / scale.max(1.0)).max(0.0) * lip * low * low;
            for channel in &mut pixel[..3] {
                let dark = *channel as f32 * (1.0 - shadow);
                *channel = (dark + (255.0 - dark) * glow).round() as u8;
            }
        }
    }
}

/// How far a pixel is from the edge of a rounded rectangle, negative inside.
fn outline(x: i32, y: i32, area: &RECT, radius: f32) -> f32 {
    let far = |at: i32, from: i32, to: i32| (at as f32 + 0.5 - (from + to) as f32 / 2.0).abs() - (to - from) as f32 / 2.0 + radius;
    let (dx, dy) = (far(x, area.left, area.right), far(y, area.top, area.bottom));
    dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - radius
}

/// `back` moved towards `color`, by `part` of 100.
pub fn mix(back: u32, color: u32, part: u32) -> u32 {
    let channel = |shift: u32| (((back >> shift & 0xff) * (100 - part) + (color >> shift & 0xff) * part) / 100) << shift;
    channel(16) | channel(8) | channel(0)
}

/// 0 to 255, of an RRGGBB colour.
pub fn brightness(color: u32) -> i32 {
    let [_, r, g, b] = color.to_be_bytes().map(i32::from);
    (r * 299 + g * 587 + b * 114) / 1000
}

/// A colour that cannot be read on this background gives way to a plain one.
pub fn ink(color: u32, back: u32, part: u32) -> u32 {
    if (brightness(color) - brightness(back)).abs() >= 60 {
        return color;
    }
    mix(back, if brightness(back) > 128 { 0x1a1a1a } else { 0xffffff }, part)
}

pub fn bitmap_info(width: i32, height: i32) -> BITMAPINFO {
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height, // top row first
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    }
}
