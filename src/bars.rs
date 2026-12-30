//! Finds the WinRust bars and the room between their icons.
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::BOOL;

#[derive(Clone, Copy)]
pub struct Bar {
    pub hwnd: HWND,
    pub area: RECT,
    pub dpi: i32,
}

/// The visible horizontal bars: the main one first, then the other screens' from left to right.
pub fn find() -> Vec<Bar> {
    unsafe extern "system" fn each(hwnd: HWND, found: LPARAM) -> BOOL {
        unsafe {
            let mut name = [0u16; 32];
            let length = GetClassNameW(hwnd, &mut name) as usize;
            let main = match String::from_utf16_lossy(&name[..length]).as_str() {
                "topbar" => true,
                "topbar_second" => false,
                _ => return true.into(),
            };
            let mut area = RECT::default();
            if IsWindowVisible(hwnd).as_bool() && GetWindowRect(hwnd, &mut area).is_ok() && area.right - area.left > area.bottom - area.top {
                let found = &mut *(found.0 as *mut Vec<(bool, Bar)>);
                found.push((main, Bar { hwnd, area, dpi: GetDpiForWindow(hwnd).max(96) as i32 }));
            }
            true.into()
        }
    }
    let mut found: Vec<(bool, Bar)> = Vec::new();
    let _ = unsafe { EnumWindows(Some(each), LPARAM(&raw mut found as isize)) };
    found.sort_by_key(|(main, bar)| (!main, bar.area.left));
    found.into_iter().map(|(_, bar)| bar).collect()
}

/// The parts of the bar without icons, as (left, right) from the bar's left edge. Reads the bar's own picture, so the
/// widget on top of it does not count.
pub fn free_spans(bar: &Bar) -> Vec<(i32, i32)> {
    let (width, height) = (bar.area.right - bar.area.left, bar.area.bottom - bar.area.top);
    let whole = vec![(0, width)];
    unsafe {
        let source = GetDC(Some(bar.hwnd));
        let dc = CreateCompatibleDC(Some(source));
        let mut bits = std::ptr::null_mut();
        let bitmap = CreateDIBSection(Some(source), &crate::draw::bitmap_info(width, height), DIB_RGB_COLORS, &mut bits, None, 0);
        let spans = bitmap.map_or(whole, |bitmap| {
            let old = SelectObject(dc, bitmap.into());
            let _ = BitBlt(dc, 0, 0, width, height, Some(source), 0, 0, SRCCOPY);
            let _ = GdiFlush();
            let pixels = std::slice::from_raw_parts(bits.cast::<[u8; 4]>(), (width * height) as usize);
            let spans = empty_runs(pixels, width as usize, height as usize, 8 * bar.dpi as usize / 96);
            SelectObject(dc, old);
            let _ = DeleteObject(bitmap.into());
            spans
        });
        let _ = DeleteDC(dc);
        ReleaseDC(Some(bar.hwnd), source);
        spans
    }
}

/// Runs of columns without a sharp edge, `pad` away from the ones that have it. Gradients have none.
fn empty_runs(pixels: &[[u8; 4]], width: usize, height: usize, pad: usize) -> Vec<(i32, i32)> {
    let differ = |a: [u8; 4], b: [u8; 4]| (0..3).any(|c| a[c].abs_diff(b[c]) > 24);
    // the bar's own border runs along its top or bottom
    let busy = |x: usize| (height / 8..height - height / 8).any(|y| differ(pixels[y * width + x], pixels[(y - 1) * width + x]));
    let mut runs = Vec::new();
    let mut start = 0;
    for x in 0..=width {
        if x == width || busy(x) {
            let left = if start == 0 { 0 } else { start + pad };
            let right = if x == width { width } else { x.saturating_sub(pad) };
            if right > left {
                runs.push((left as i32, right as i32));
            }
            start = x + 1;
        }
    }
    runs
}

/// The spans without the part from `left` to `right`, which something else covers.
pub fn without(spans: &[(i32, i32)], left: i32, right: i32) -> Vec<(i32, i32)> {
    let parts = spans.iter().flat_map(|&(from, to)| [(from, to.min(left)), (from.max(right), to)]);
    parts.filter(|(from, to)| to > from).collect()
}

/// Where a widget that wants its right edge at `right` goes: the span with the most room for it, then the nearest.
/// Narrower than `width` if it must be, None when not even `least` fits.
pub fn fit(spans: &[(i32, i32)], right: i32, width: i32, least: i32) -> Option<(i32, i32)> {
    let places = spans.iter().filter(|(from, to)| to - from >= least).map(|&(from, to)| {
        let width = width.min(to - from);
        ((right - width).clamp(from, to - width), width)
    });
    places.min_by_key(|&(left, width)| (-width, (left + width - right).abs()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_split_the_bar() {
        let (width, height) = (200, 40);
        // a vertical gradient with one icon at 90..110
        let mut pixels: Vec<[u8; 4]> = (0..width * height).map(|i| [(i / width) as u8 * 2; 4]).collect();
        for y in 15..25 {
            for x in 90..110 {
                pixels[y * width + x] = [255; 4];
            }
        }
        assert_eq!(empty_runs(&pixels, width, height, 5), [(0, 85), (115, 200)]);
    }

    #[test]
    fn keeps_clear_of_another_widget() {
        assert_eq!(without(&[(0, 100), (150, 600)], 300, 400), [(0, 100), (150, 300), (400, 600)]);
        assert_eq!(without(&[(0, 100)], 0, 200), []);
    }

    #[test]
    fn goes_where_there_is_room() {
        let spans = [(0, 100), (150, 600), (700, 1200)];
        assert_eq!(fit(&spans, 500, 300, 80), Some((200, 300)));
        assert_eq!(fit(&spans, 650, 300, 80), Some((300, 300))); // over an icon: moves aside
        assert_eq!(fit(&spans, 90, 300, 80), Some((150, 300))); // too narrow there: the next span
        assert_eq!(fit(&[(0, 100)], 90, 300, 80), Some((0, 100))); // shrinks
        assert_eq!(fit(&[(0, 100)], 90, 300, 120), None);
    }
}
