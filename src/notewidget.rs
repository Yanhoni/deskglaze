//! 桌面便利贴 / 贴纸组件（文字 / 鼓励语 / 图片 / 动态 GIF）：
//! - 支持多张便利贴，状态保存在 <data>/notes.state
//! - 支持自由拖动移动（带 22px 磁吸对齐，按住 Alt 自由拖动）
//! - 支持滚轮 / 右下角手柄放大缩小（0.45x ~ 2.4x）
//! - 支持 Shift+滚轮 / 顶部圆点手柄任意旋转（-180° ~ 180°，自动扩大画布绝不裁切）
//! - 支持 Ctrl+滚轮调节透明度（15% ~ 95%）
//! - 支持拖拽 PNG / JPG / GIF / WEBP / BMP 到便利贴上直接贴图/动图，或开启无边框贴纸模式
//! - 双击文字或点编辑图标弹出原生 Win32 多行中文 IME 编辑窗
use crate::app::App;
use crate::config;
use crate::gfx::*;
use crate::popup::{self, mi, sep, Act};
use crate::SURF_CLASS;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Mutex;
use std::time::Instant;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap;
use windows::Win32::Graphics::Gdi::{CreateFontW, DeleteObject, HFONT};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::Dialogs::{GetOpenFileNameW, OPENFILENAMEW, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, ReleaseCapture, SetCapture, VK_CONTROL, VK_MENU, VK_SHIFT};
use windows::Win32::UI::Shell::DragAcceptFiles;
use windows::Win32::UI::WindowsAndMessaging::*;

const BASE_TEXT_W: f32 = 260.0;
const BASE_MEDIA_W: f32 = 220.0;
const MIN_H: f32 = 110.0;
const MAX_H: f32 = 280.0;
const RAD: f32 = 18.0;
const PAD: f32 = 28.0;
const DEFAULT_X: f32 = 64.0;
const DEFAULT_Y: f32 = 260.0;
const MAX_GIF_FRAMES: u32 = 96;
const MAX_MEDIA_DIM: f32 = 420.0;

pub const QUOTES: [&str; 10] = [
    "慢慢来，每一步都在向更好的自己靠近 ✨",
    "今天的你，也已经做得足够好了。",
    "保持热爱，奔赴下一场山海。",
    "先完成，再完美；先出发，再加速。",
    "允许自己休息一下，是为了走得更远。",
    "别害怕慢一点，只要一直在往前走。",
    "你比自己想象中更有力量。",
    "把注意力放在当下这一件小事上。",
    "风雨总会停，天总会亮的。",
    "记得多喝水，记得抬头看看天空。",
];

static EDITING: AtomicBool = AtomicBool::new(false);
static PENDING_EDIT: Mutex<Option<(u32, String)>> = Mutex::new(None);
static PENDING_MEDIA: Mutex<Option<(u32, String)>> = Mutex::new(None);

#[derive(Clone, Copy, PartialEq, Eq)]
enum NHit {
    Drag,
    Edit,
    PickMedia,
    NextQuote,
    PinTop,
    Close,
    Rotate,
    Resize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DragMode {
    None,
    Move,
    Rotate,
    Resize,
}

pub struct MediaFrame {
    pub bmp: ID2D1Bitmap,
    pub delay_ms: u32,
}

pub struct NoteMedia {
    pub path: String,
    pub w: u32,
    pub h: u32,
    pub frames: Vec<MediaFrame>,
    pub idx: usize,
    pub last: Instant,
}

pub struct NoteData {
    pub id: u32,
    pub at: (f32, f32),
    pub scale: f32,
    pub rot: f32,
    pub alpha: f32,
    pub top: bool,
    pub frameless: bool,
    pub media_path: String,
    pub text: String,
    pub quote_idx: usize,
}

impl NoteData {
    fn default_note(id: u32, offset: f32) -> NoteData {
        NoteData {
            id,
            at: (DEFAULT_X + offset, DEFAULT_Y + offset),
            scale: 1.0,
            rot: 0.0,
            alpha: 0.34,
            top: false,
            frameless: false,
            media_path: String::new(),
            text: QUOTES[0].to_string(),
            quote_idx: 0,
        }
    }
}

pub struct NoteWin {
    pub data: NoteData,
    pub surf: Surface,
    pub media: Option<NoteMedia>,
    pub base_size: (f32, f32),
    pub win_size: (f32, f32),
    pub mouse_local: (f32, f32),
    pub hover: bool,
    drag_mode: DragMode,
    moved: bool,
    grab_offset: (f32, f32),
    grab_dist: f32,
    grab_scale: f32,
    grab_angle: f32,
    grab_rot: f32,
    last_click: Option<Instant>,
    pub dirty: bool,
    hits: Vec<(R, NHit)>,
}

fn state_path() -> PathBuf {
    config::dir().join("notes.state")
}

fn esc_text(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\n', "\\n").replace('\r', "")
}

fn unesc_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('\\') => out.push('\\'),
                Some(o) => { out.push('\\'); out.push(o); }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn load_notes() -> Vec<NoteData> {
    let Ok(raw) = std::fs::read_to_string(state_path()) else {
        return vec![NoteData::default_note(1, 0.0)];
    };
    let mut out = Vec::new();
    for line in raw.lines() {
        let parts: Vec<&str> = line.splitn(10, '\t').collect();
        if parts.len() < 10 { continue; }
        let Ok(id) = parts[0].parse::<u32>() else { continue };
        let x = parts[1].parse::<f32>().unwrap_or(DEFAULT_X);
        let y = parts[2].parse::<f32>().unwrap_or(DEFAULT_Y);
        let scale = parts[3].parse::<f32>().unwrap_or(1.0).clamp(0.45, 2.4);
        let rot = parts[4].parse::<f32>().unwrap_or(0.0).clamp(-180.0, 180.0);
        let alpha = parts[5].parse::<f32>().unwrap_or(0.34).clamp(0.15, 0.95);
        let top = parts[6] == "1";
        let frameless = parts[7] == "1";
        let media_path = unesc_text(parts[8]);
        let text = unesc_text(parts[9]);
        out.push(NoteData {
            id,
            at: (x, y),
            scale,
            rot,
            alpha,
            top,
            frameless,
            media_path,
            text,
            quote_idx: 0,
        });
    }
    if out.is_empty() {
        out.push(NoteData::default_note(1, 0.0));
    }
    out
}

fn save_notes(notes: &[NoteWin]) {
    let mut buf = String::new();
    for n in notes {
        let d = &n.data;
        buf.push_str(&format!(
            "{}\t{:.1}\t{:.1}\t{:.3}\t{:.1}\t{:.2}\t{}\t{}\t{}\t{}\n",
            d.id,
            d.at.0,
            d.at.1,
            d.scale,
            d.rot,
            d.alpha,
            u8::from(d.top),
            u8::from(d.frameless),
            esc_text(&d.media_path),
            esc_text(&d.text),
        ));
    }
    let _ = std::fs::write(state_path(), buf);
}

fn is_media_ext(path: &str) -> bool {
    let low = path.to_lowercase();
    low.ends_with(".png")
        || low.ends_with(".jpg")
        || low.ends_with(".jpeg")
        || low.ends_with(".gif")
        || low.ends_with(".webp")
        || low.ends_with(".bmp")
}

unsafe fn meta_u32(rdr: &IWICMetadataQueryReader, key: PCWSTR) -> Option<u32> {
    use windows::Win32::System::Com::StructuredStorage::{PropVariantToStringAlloc, PROPVARIANT};
    let mut pv = PROPVARIANT::default();
    rdr.GetMetadataByName(key, &mut pv).ok()?;
    let p = PropVariantToStringAlloc(&pv).ok()?;
    let s = p.to_string().ok();
    CoTaskMemFree(Some(p.0 as _));
    s?.trim().parse::<u32>().ok()
}

fn load_media(g: &Gfx, path: &str) -> Option<NoteMedia> {
    if path.is_empty() || !std::path::Path::new(path).exists() {
        return None;
    }
    unsafe {
        let f: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let dec = f
            .CreateDecoderFromFilename(
                &HSTRING::from(path),
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            )
            .ok()?;
        let count = dec.GetFrameCount().ok()?.clamp(1, MAX_GIF_FRAMES);
        let first = dec.GetFrame(0).ok()?;
        let (mut iw, mut ih) = (0u32, 0u32);
        first.GetSize(&mut iw, &mut ih).ok()?;
        if iw == 0 || ih == 0 {
            return None;
        }
        let scale = (MAX_MEDIA_DIM / iw.max(ih) as f32).min(1.0);
        let (tw, th) = (
            ((iw as f32 * scale).round() as u32).max(1),
            ((ih as f32 * scale).round() as u32).max(1),
        );

        let mut frames = Vec::with_capacity(count as usize);
        if count == 1 {
            let conv = f.CreateFormatConverter().ok()?;
            let src: IWICBitmapSource = if (tw, th) != (iw, ih) {
                let sc = f.CreateBitmapScaler().ok()?;
                sc.Initialize(&first, tw, th, WICBitmapInterpolationModeFant).ok()?;
                sc.into()
            } else {
                first.into()
            };
            conv.Initialize(
                &src,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .ok()?;
            let mut px = vec![0u8; (tw * th * 4) as usize];
            conv.CopyPixels(std::ptr::null(), tw * 4, &mut px).ok()?;
            let bmp = g.bitmap_wh(tw, th, &px)?;
            frames.push(MediaFrame { bmp, delay_ms: 0 });
        } else {
            let mut canvas = vec![0u8; (iw * ih * 4) as usize];
            let mut raw = vec![0u8; (iw * ih * 4) as usize];
            for fi in 0..count {
                let Ok(fr) = dec.GetFrame(fi) else { continue };
                let (mut fw, mut fh) = (0u32, 0u32);
                if fr.GetSize(&mut fw, &mut fh).is_err() || fw == 0 || fh == 0 {
                    continue;
                }
                let (mut fx, mut fy, mut delay_ms, mut disposal) = (0u32, 0u32, 80u32, 0u32);
                if let Ok(mr) = fr.GetMetadataQueryReader() {
                    if let Some(l) = meta_u32(&mr, w!("/imgdesc/Left")) { fx = l; }
                    if let Some(t) = meta_u32(&mr, w!("/imgdesc/Top")) { fy = t; }
                    if let Some(d) = meta_u32(&mr, w!("/grctlext/Delay")) {
                        delay_ms = (d * 10).clamp(30, 1000);
                    }
                    if let Some(dp) = meta_u32(&mr, w!("/grctlext/Disposal")) { disposal = dp; }
                }
                let Ok(conv) = f.CreateFormatConverter() else { continue };
                if conv
                    .Initialize(
                        &fr,
                        &GUID_WICPixelFormat32bppPBGRA,
                        WICBitmapDitherTypeNone,
                        None,
                        0.0,
                        WICBitmapPaletteTypeCustom,
                    )
                    .is_err()
                {
                    continue;
                }
                let stride = fw * 4;
                raw.resize((stride * fh) as usize, 0);
                if conv.CopyPixels(std::ptr::null(), stride, &mut raw).is_err() {
                    continue;
                }
                let prev_canvas = if disposal == 3 { Some(canvas.clone()) } else { None };
                // Alpha-composite frame onto full GIF canvas
                for row in 0..fh {
                    let dy = fy + row;
                    if dy >= ih { break; }
                    for col in 0..fw {
                        let dx = fx + col;
                        if dx >= iw { break; }
                        let si = ((row * fw + col) * 4) as usize;
                        let di = ((dy * iw + dx) * 4) as usize;
                        let sa = raw[si + 3] as f32 / 255.0;
                        if sa >= 0.996 {
                            canvas[di..di + 4].copy_from_slice(&raw[si..si + 4]);
                        } else if sa > 0.004 {
                            let inv = 1.0 - sa;
                            for ch in 0..3 {
                                canvas[di + ch] = (raw[si + ch] as f32 + canvas[di + ch] as f32 * inv).min(255.0) as u8;
                            }
                            canvas[di + 3] = (raw[si + 3] as f32 + canvas[di + 3] as f32 * inv).min(255.0) as u8;
                        }
                    }
                }
                // Downscale canvas to (tw, th) with nearest/bilinear fast box
                let scaled = if (tw, th) != (iw, ih) {
                    let mut out = vec![0u8; (tw * th * 4) as usize];
                    for y in 0..th {
                        let sy = (y as u64 * ih as u64 / th as u64) as u32;
                        for x in 0..tw {
                            let sx = (x as u64 * iw as u64 / tw as u64) as u32;
                            let si = ((sy * iw + sx) * 4) as usize;
                            let di = ((y * tw + x) * 4) as usize;
                            out[di..di + 4].copy_from_slice(&canvas[si..si + 4]);
                        }
                    }
                    out
                } else {
                    canvas.clone()
                };
                if let Some(bmp) = g.bitmap_wh(tw, th, &scaled) {
                    frames.push(MediaFrame { bmp, delay_ms });
                }
                // Handle disposal method for next frame
                if disposal == 2 {
                    for row in 0..fh {
                        let dy = fy + row;
                        if dy >= ih { break; }
                        for col in 0..fw {
                            let dx = fx + col;
                            if dx >= iw { break; }
                            let di = ((dy * iw + dx) * 4) as usize;
                            canvas[di..di + 4].fill(0);
                        }
                    }
                } else if let Some(prev) = prev_canvas {
                    canvas = prev;
                }
            }
        }
        if frames.is_empty() {
            return None;
        }
        Some(NoteMedia {
            path: path.to_string(),
            w: tw,
            h: th,
            frames,
            idx: 0,
            last: Instant::now(),
        })
    }
}

fn make_surf(g: &Gfx, scale: f32, top: bool) -> windows::core::Result<Surface> {
    let surf = Surface::new(g, SURF_CLASS, false, scale)?;
    if top {
        unsafe {
            let _ = SetWindowPos(
                surf.hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    } else {
        surf.sink();
    }
    unsafe {
        DragAcceptFiles(surf.hwnd, true);
        for m in [WM_DROPFILES, 0x49] {
            let _ = ChangeWindowMessageFilterEx(surf.hwnd, m, MSGFLT_ALLOW, None);
        }
    }
    Ok(surf)
}

impl NoteWin {
    fn new(g: &Gfx, data: NoteData, scale: f32) -> windows::core::Result<NoteWin> {
        let surf = make_surf(g, scale, data.top)?;
        let media = load_media(g, &data.media_path);
        Ok(NoteWin {
            data,
            surf,
            media,
            base_size: (BASE_TEXT_W, MIN_H),
            win_size: (BASE_TEXT_W + PAD * 2.0, MIN_H + PAD * 2.0),
            mouse_local: (-1000.0, -1000.0),
            hover: false,
            drag_mode: DragMode::None,
            moved: false,
            grab_offset: (0.0, 0.0),
            grab_dist: 1.0,
            grab_scale: 1.0,
            grab_angle: 0.0,
            grab_rot: 0.0,
            last_click: None,
            dirty: true,
            hits: vec![],
        })
    }

    fn compute_base_size(&self, g: &Gfx) -> (f32, f32) {
        if let Some(m) = &self.media {
            let aspect = (m.h as f32 / m.w.max(1) as f32).clamp(0.35, 2.0);
            let h = (BASE_MEDIA_W * aspect).clamp(90.0, 320.0);
            return (BASE_MEDIA_W, h);
        }
        let lines = wrap_lines(g, &self.data.text, BASE_TEXT_W - 36.0, 14.5);
        let h = (50.0 + lines.len() as f32 * 22.0 + 18.0).clamp(MIN_H, MAX_H);
        (BASE_TEXT_W, h)
    }

    fn rotated_win_size(cw: f32, ch: f32, rot_deg: f32) -> (f32, f32) {
        let rad = rot_deg.to_radians();
        let (c, sn) = (rad.cos().abs(), rad.sin().abs());
        (cw * c + ch * sn + PAD * 2.0, cw * sn + ch * c + PAD * 2.0)
    }

    fn to_card_local(&self, lx: f32, ly: f32) -> (f32, f32) {
        let (wx, wy) = (self.win_size.0 * 0.5, self.win_size.1 * 0.5);
        let (dx, dy) = (lx - wx, ly - wy);
        let rad = (-self.data.rot).to_radians();
        let (c, sn) = (rad.cos(), rad.sin());
        let rx = dx * c - dy * sn;
        let ry = dx * sn + dy * c;
        let (cw, ch) = (self.base_size.0 * self.data.scale, self.base_size.1 * self.data.scale);
        ((rx + cw * 0.5) / self.data.scale, (ry + ch * 0.5) / self.data.scale)
    }

    fn hit_at(&self, bx: f32, by: f32) -> Option<NHit> {
        self.hits.iter().rev().find(|(r, _)| r.has(bx, by)).map(|(_, h)| *h)
    }

    fn moving(&self) -> bool {
        self.surf.shown.get() && self.media.as_ref().is_some_and(|m| m.frames.len() > 1)
    }
}

fn wrap_lines(g: &Gfx, text: &str, max_w: f32, size: f32) -> Vec<String> {
    let mut lines = Vec::new();
    for para in text.split('\n') {
        if para.is_empty() {
            lines.push(String::new());
            continue;
        }
        let mut cur = String::new();
        for ch in para.chars() {
            let mut next = cur.clone();
            next.push(ch);
            if !cur.is_empty() && g.width(&next, size, false) > max_w {
                lines.push(cur);
                cur = ch.to_string();
            } else {
                cur = next;
            }
        }
        lines.push(cur);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

fn open_editor(ctl: HWND, note_id: u32, current: String) {
    if EDITING.swap(true, Relaxed) {
        return;
    }
    let ctl_raw = ctl.0 as isize;
    let _ = std::thread::Builder::new().name("note-edit".into()).spawn(move || unsafe {
        struct EditorCtx {
            ctl: isize,
            note_id: u32,
            edit: HWND,
            font: HFONT,
            done: bool,
        }
        unsafe extern "system" fn dlg_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut EditorCtx;
            match msg {
                WM_COMMAND => {
                    let id = wp.0 & 0xFFFF;
                    if !ptr.is_null() && (id == 1 || id == 2) {
                        let ctx = &mut *ptr;
                        if id == 1 {
                            let len = GetWindowTextLengthW(ctx.edit) as usize;
                            let mut buf = vec![0u16; len + 1];
                            let n = GetWindowTextW(ctx.edit, &mut buf) as usize;
                            let txt = String::from_utf16_lossy(&buf[..n]).replace("\r\n", "\n");
                            *PENDING_EDIT.lock().unwrap() = Some((ctx.note_id, txt));
                            let _ = PostMessageW(Some(HWND(ctx.ctl as _)), crate::WM_NOTE, WPARAM(crate::NOTE_NOTE), LPARAM(0));
                        }
                        ctx.done = true;
                        let _ = DestroyWindow(hwnd);
                        return LRESULT(0);
                    }
                }
                WM_CLOSE => {
                    if !ptr.is_null() { (*ptr).done = true; }
                    let _ = DestroyWindow(hwnd);
                    return LRESULT(0);
                }
                WM_DESTROY => {
                    PostQuitMessage(0);
                    return LRESULT(0);
                }
                _ => {}
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }

        let hi: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let cls = w!("DeskGlazeNoteEditor");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(dlg_proc),
            hInstance: hi,
            lpszClassName: cls,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: windows::Win32::Graphics::Gdi::HBRUSH(
                (windows::Win32::Graphics::Gdi::COLOR_WINDOW.0 + 1) as _,
            ),
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        let (dw, dh) = (420, 240);
        let sw = GetSystemMetrics(SM_CXSCREEN);
        let sh = GetSystemMetrics(SM_CYSCREEN);
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOPMOST,
            cls,
            w!("编辑桌面便利贴（Ctrl+Enter 保存 / Esc 取消）"),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_VISIBLE,
            (sw - dw) / 2,
            (sh - dh) / 2,
            dw,
            dh,
            None,
            None,
            Some(hi),
            None,
        ) else {
            EDITING.store(false, Relaxed);
            return;
        };

        let font = CreateFontW(
            -16, 0, 0, 0, 400, 0, 0, 0,
            windows::Win32::Graphics::Gdi::FONT_CHARSET(1),
            windows::Win32::Graphics::Gdi::FONT_OUTPUT_PRECISION(0),
            windows::Win32::Graphics::Gdi::FONT_CLIP_PRECISION(0),
            windows::Win32::Graphics::Gdi::FONT_QUALITY(5),
            0,
            w!("Microsoft YaHei UI"),
        );
        let edit = CreateWindowExW(
            WS_EX_CLIENTEDGE,
            w!("EDIT"),
            &HSTRING::from(current.replace('\n', "\r\n")),
            WS_CHILD | WS_VISIBLE | WS_VSCROLL | WINDOW_STYLE(ES_MULTILINE as u32 | ES_AUTOVSCROLL as u32 | ES_WANTRETURN as u32),
            14, 14, dw - 44, dh - 102,
            Some(hwnd),
            Some(HMENU(100 as _)),
            Some(hi),
            None,
        ).unwrap_or_default();
        let save_btn = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("BUTTON"),
            w!("保存"),
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32),
            dw - 196, dh - 76, 80, 30,
            Some(hwnd),
            Some(HMENU(1 as _)),
            Some(hi),
            None,
        ).unwrap_or_default();
        let cancel_btn = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("BUTTON"),
            w!("取消"),
            WS_CHILD | WS_VISIBLE,
            dw - 108, dh - 76, 80, 30,
            Some(hwnd),
            Some(HMENU(2 as _)),
            Some(hi),
            None,
        ).unwrap_or_default();
        if !font.is_invalid() {
            for h in [edit, save_btn, cancel_btn] {
                let _ = SendMessageW(h, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
            }
        }
        let mut ctx = EditorCtx { ctl: ctl_raw, note_id, edit, font, done: false };
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, &mut ctx as *mut EditorCtx as isize);
        let _ = SetForegroundWindow(hwnd);
        let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(Some(edit));
        let _ = SendMessageW(edit, 0x00B1 /* EM_SETSEL */, Some(WPARAM(usize::MAX)), Some(LPARAM(isize::MAX)));

        let mut msg = MSG::default();
        while !ctx.done && GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if msg.message == WM_KEYDOWN {
                let vk = msg.wParam.0 as u16;
                if vk == 27 {
                    let _ = PostMessageW(Some(hwnd), WM_COMMAND, WPARAM(2), LPARAM(0));
                    continue;
                }
                if vk == 13 && GetKeyState(VK_CONTROL.0 as i32) < 0 {
                    let _ = PostMessageW(Some(hwnd), WM_COMMAND, WPARAM(1), LPARAM(0));
                    continue;
                }
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        if !ctx.font.is_invalid() {
            let _ = DeleteObject(ctx.font.into());
        }
        EDITING.store(false, Relaxed);
    });
}

fn pick_media_file(ctl: HWND, note_id: u32) {
    let ctl_raw = ctl.0 as isize;
    let _ = std::thread::Builder::new().name("note-pick".into()).spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let mut buf = vec![0u16; 1024];
        let mut filter: Vec<u16> = "图片与动图 (*.png;*.jpg;*.jpeg;*.gif;*.webp;*.bmp)\0*.png;*.jpg;*.jpeg;*.gif;*.webp;*.bmp\0所有文件 (*.*)\0*.*\0\0".encode_utf16().collect();
        let mut ofn = OPENFILENAMEW {
            lStructSize: size_of::<OPENFILENAMEW>() as u32,
            lpstrFilter: PCWSTR(filter.as_mut_ptr()),
            lpstrFile: windows::core::PWSTR(buf.as_mut_ptr()),
            nMaxFile: buf.len() as u32,
            Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
            ..Default::default()
        };
        if GetOpenFileNameW(&mut ofn).as_bool() {
            let len = buf.iter().position(|&c| c == 0).unwrap_or(0);
            let path = String::from_utf16_lossy(&buf[..len]);
            if !path.is_empty() {
                *PENDING_MEDIA.lock().unwrap() = Some((note_id, path));
                let _ = PostMessageW(Some(HWND(ctl_raw as _)), crate::WM_NOTE, WPARAM(crate::NOTE_NOTE), LPARAM(0));
            }
        }
        CoUninitialize();
    });
}

impl App {
    pub fn note_sync(&mut self) {
        if self.away() { return; }
        if !self.cfg.desk_note {
            self.notes.clear();
            return;
        }
        if self.notes.is_empty() {
            let list = load_notes();
            for d in list {
                if let Ok(n) = NoteWin::new(&self.g, d, self.scale) {
                    self.notes.push(n);
                }
            }
        } else {
            let scale = self.scale;
            for n in &mut self.notes {
                if n.surf.scale != scale {
                    if let Ok(ns) = make_surf(&self.g, scale, n.data.top) {
                        n.surf = ns;
                    }
                }
                n.dirty = true;
            }
        }
        self.note_draw_all();
    }

    pub fn note_rebuild(&mut self) {
        if self.away() { return; }
        if !self.cfg.desk_note {
            self.notes.clear();
            return;
        }
        if !self.notes.is_empty() {
            save_notes(&self.notes);
        }
        self.notes.clear();
        self.note_sync();
    }

    pub fn note_follow(&mut self) {
        if self.away() || !self.cfg.desk_note { return; }
        let s = self.scale;
        let q = self.screen;
        for i in 0..self.notes.len() {
            let (cx, cy, top, shown) = {
                let n = &self.notes[i];
                (
                    q.left + (n.data.at.0 * s).round() as i32,
                    q.top + (n.data.at.1 * s).round() as i32,
                    n.data.top,
                    n.surf.shown.get(),
                )
            };
            if self.point_screen_full(cx, cy) {
                if shown { self.notes[i].surf.show(false); }
            } else if !shown {
                self.notes[i].dirty = true;
                self.note_draw_one(i);
            } else if !top {
                self.notes[i].surf.follow();
            }
        }
    }

    pub fn note_moving(&self) -> bool {
        self.cfg.desk_note && self.notes.iter().any(|n| n.moving())
    }

    pub fn note_tick(&mut self) {
        if self.away() || !self.cfg.desk_note { return; }
        let mut redraw = Vec::new();
        for (i, n) in self.notes.iter_mut().enumerate() {
            if !n.surf.shown.get() { continue; }
            if let Some(m) = &mut n.media {
                if m.frames.len() > 1 {
                    let delay = m.frames[m.idx].delay_ms.max(30) as u128;
                    if m.last.elapsed().as_millis() >= delay {
                        m.idx = (m.idx + 1) % m.frames.len();
                        m.last = Instant::now();
                        n.dirty = true;
                        redraw.push(i);
                    }
                }
            }
        }
        for i in redraw {
            self.note_draw_one(i);
        }
    }

    pub fn note_draw_all(&mut self) {
        if self.away() || !self.cfg.desk_note { return; }
        for i in 0..self.notes.len() {
            self.notes[i].dirty = true;
            self.note_draw_one(i);
        }
    }

    pub fn note_draw_one(&mut self, idx: usize) {
        if self.away() || idx >= self.notes.len() { return; }
        let s = self.scale;
        let q = self.screen;
        let cx_px = q.left + (self.notes[idx].data.at.0 * s).round() as i32;
        let cy_px = q.top + (self.notes[idx].data.at.1 * s).round() as i32;
        if self.point_screen_full(cx_px, cy_px) {
            if self.notes[idx].surf.shown.get() { self.notes[idx].surf.show(false); }
            return;
        }
        let base = self.notes[idx].compute_base_size(&self.g);
        let scale_n = self.notes[idx].data.scale;
        let rot = self.notes[idx].data.rot;
        let (cw, ch) = (base.0 * scale_n, base.1 * scale_n);
        let (ww, wh) = NoteWin::rotated_win_size(cw, ch, rot);
        let (pw, ph) = ((ww * s).ceil() as i32, (wh * s).ceil() as i32);
        let (px, py) = (cx_px - pw / 2, cy_px - ph / 2);

        let look = (self.cfg.style, self.notes[idx].data.alpha);
        let blur = self.cfg.blur;
        let frameless = self.notes[idx].data.frameless;
        let desk_ink = self.desktop_ink(self.notes[idx].data.alpha, self.notes[idx].surf.live_lum());
        let hover = self.notes[idx].hover;
        let is_top = self.notes[idx].data.top;
        let has_media = self.notes[idx].media.is_some();
        let (mx, my) = self.notes[idx].mouse_local;
        let text = self.notes[idx].data.text.clone();
        let mut hits = Vec::new();

        let n = &mut self.notes[idx];
        n.base_size = base;
        n.win_size = (ww, wh);
        n.surf.place(px, py, pw, ph);
        n.surf.liquid.set(look.0 == config::LIQUID);
        if frameless && has_media {
            n.surf.glass(None, RAD, blur);
        } else {
            let plate = R::new((ww - cw) * 0.5, (wh - ch) * 0.5, cw, ch);
            n.surf.glass((look.0 < config::CLEAR).then_some(plate), RAD * scale_n, blur);
        }

        let media_frame = n.media.as_ref().map(|m| m.frames[m.idx].bmp.clone());
        let media_dims = n.media.as_ref().map(|m| (m.w, m.h));
        let drag_mode = n.drag_mode;

        n.surf.draw(&self.g, |g| {
            g.desktop_ink.set(Some(desk_ink));
            let (cx, cy) = (ww * 0.5, wh * 0.5);
            g.rotated(cx, cy, rot, || {
                let plate = R::new(cx - cw * 0.5, cy - ch * 0.5, cw, ch);
                if !(frameless && has_media) {
                    g.plate(plate, RAD * scale_n, look);
                }
                g.shifted(plate.x, plate.y, || {
                    let (bw, bh) = base;
                    g.scaled(scale_n, scale_n, || {
                        let (fg, fg2) = (g.fg(), g.fg2());
                        hits.push((R::new(0.0, 0.0, bw, bh), NHit::Drag));

                        if let (Some(bmp), Some((mw, mh))) = (media_frame.as_ref(), media_dims) {
                            let pad_m = if frameless { 0.0 } else { 8.0 };
                            let avail_w = (bw - pad_m * 2.0).max(20.0);
                            let avail_h = (bh - pad_m * 2.0).max(20.0);
                            let k = (avail_w / mw.max(1) as f32).min(avail_h / mh.max(1) as f32);
                            let (dw, dh) = (mw as f32 * k, mh as f32 * k);
                            let img_r = R::new((bw - dw) * 0.5, (bh - dh) * 0.5, dw, dh);
                            if frameless {
                                g.image(bmp, img_r, 1.0);
                            } else {
                                g.image_round(bmp, img_r, (RAD - 4.0).max(4.0));
                            }
                        } else {
                            // 顶部小标题
                            g.circle(18.0, 20.0, 3.5, g.accent);
                            g.text("今日小贴", R::new(28.0, 10.0, 96.0, 20.0), 12.0, true, Al::L, fg2);
                            // 正文换行显示
                            let lines = wrap_lines(g, &text, bw - 36.0, 14.5);
                            let mut ly = 44.0;
                            for line in lines {
                                if ly > bh - 20.0 { break; }
                                g.text(&line, R::new(18.0, ly, bw - 36.0, 22.0), 14.5, false, Al::L, fg);
                                ly += 22.0;
                            }
                        }

                        // 悬停或拖拽操作时显示工具按钮与旋转/缩放手柄
                        if hover || drag_mode != DragMode::None {
                            let btn_bg = rgba(0x000000, if g.lit() { 0.36 } else { 0.14 });
                            let btn_fg = fg;
                            let over = |r: R| r.has(mx, my);
                            let bar_y = if has_media { 8.0 } else { 9.0 };
                            let mut bx = bw - 28.0;

                            let close_r = R::new(bx, bar_y, 20.0, 20.0);
                            g.fill(close_r, 10.0, if over(close_r) { rgba(0xFF453A, 0.88) } else { btn_bg });
                            g.glyph(0xE711, close_r, 8.5, if over(close_r) { rgba(0xFFFFFF, 1.0) } else { btn_fg });
                            hits.push((close_r, NHit::Close));
                            bx -= 23.0;

                            let pin_r = R::new(bx, bar_y, 20.0, 20.0);
                            g.fill(pin_r, 10.0, if is_top { C { a: 0.36, ..g.accent } } else { btn_bg });
                            g.glyph(if is_top { 0xE77A } else { 0xE718 }, pin_r, 9.5, if is_top { g.accent } else { btn_fg });
                            hits.push((pin_r, NHit::PinTop));
                            bx -= 23.0;

                            let img_r = R::new(bx, bar_y, 20.0, 20.0);
                            g.fill(img_r, 10.0, if over(img_r) { g.hover() } else { btn_bg });
                            g.glyph(0xE91B, img_r, 9.5, btn_fg);
                            hits.push((img_r, NHit::PickMedia));
                            bx -= 23.0;

                            if !has_media {
                                let q_r = R::new(bx, bar_y, 20.0, 20.0);
                                g.fill(q_r, 10.0, if over(q_r) { g.hover() } else { btn_bg });
                                g.glyph(0xE72C, q_r, 9.5, btn_fg);
                                hits.push((q_r, NHit::NextQuote));
                                bx -= 23.0;

                                let ed_r = R::new(bx, bar_y, 20.0, 20.0);
                                g.fill(ed_r, 10.0, if over(ed_r) { g.hover() } else { btn_bg });
                                g.glyph(0xE70F, ed_r, 9.5, btn_fg);
                                hits.push((ed_r, NHit::Edit));
                            }

                            // 顶部居中旋转手柄
                            let rot_r = R::new(bw * 0.5 - 10.0, -22.0, 20.0, 20.0);
                            g.fill(rot_r, 10.0, if drag_mode == DragMode::Rotate || over(rot_r) { g.accent } else { btn_bg });
                            g.glyph(0xE7AD, rot_r, 9.5, if drag_mode == DragMode::Rotate || over(rot_r) { rgba(0xFFFFFF, 1.0) } else { btn_fg });
                            hits.push((rot_r, NHit::Rotate));

                            // 右下角缩放手柄
                            let rs_r = R::new(bw - 18.0, bh - 18.0, 18.0, 18.0);
                            g.fill(rs_r, 9.0, if drag_mode == DragMode::Resize || over(rs_r) { g.accent } else { btn_bg });
                            g.glyph(0xE740, rs_r, 8.5, if drag_mode == DragMode::Resize || over(rs_r) { rgba(0xFFFFFF, 1.0) } else { btn_fg });
                            hits.push((rs_r, NHit::Resize));
                        }
                    });
                });
            });
            g.desktop_ink.set(None);
        });

        n.hits = hits;
        n.dirty = false;
        if !n.surf.shown.get() {
            n.surf.show(true);
        }
    }

    pub fn note_apply_pending(&mut self) {
        if self.away() { return; }
        if let Some((id, txt)) = PENDING_EDIT.lock().unwrap().take() {
            if let Some(idx) = self.notes.iter().position(|n| n.data.id == id) {
                self.notes[idx].data.text = txt;
                self.notes[idx].data.media_path.clear();
                self.notes[idx].media = None;
                self.notes[idx].dirty = true;
                save_notes(&self.notes);
                self.note_draw_one(idx);
            }
        }
        if let Some((id, path)) = PENDING_MEDIA.lock().unwrap().take() {
            if let Some(idx) = self.notes.iter().position(|n| n.data.id == id) {
                let low = path.to_lowercase();
                if let Some(m) = load_media(&self.g, &path) {
                    self.notes[idx].data.media_path = path;
                    if low.ends_with(".gif") || low.ends_with(".png") {
                        self.notes[idx].data.frameless = true;
                    }
                    self.notes[idx].media = Some(m);
                    self.notes[idx].dirty = true;
                    save_notes(&self.notes);
                    self.note_draw_one(idx);
                    self.anim();
                }
            }
        }
    }

    pub fn note_new(&mut self) {
        if self.away() { return; }
        if !self.cfg.desk_note {
            self.cfg.desk_note = true;
            self.cfg.save();
        }
        let next_id = self.notes.iter().map(|n| n.data.id).max().unwrap_or(0) + 1;
        let offset = ((next_id.saturating_sub(1)) % 6) as f32 * 26.0;
        let mut d = NoteData::default_note(next_id, offset);
        d.quote_idx = (next_id as usize) % QUOTES.len();
        d.text = QUOTES[d.quote_idx].to_string();
        if let Ok(n) = NoteWin::new(&self.g, d, self.scale) {
            self.notes.push(n);
            let idx = self.notes.len() - 1;
            save_notes(&self.notes);
            self.note_draw_one(idx);
        }
    }

    pub fn note_action(&mut self, act: &Act) -> bool {
        match act {
            Act::NoteNew => { self.note_new(); true }
            Act::NoteEdit(id) => {
                if let Some(n) = self.notes.iter().find(|n| n.data.id == *id) {
                    open_editor(self.ctl, *id, n.data.text.clone());
                }
                true
            }
            Act::NoteQuote(id) => {
                if let Some(idx) = self.notes.iter().position(|n| n.data.id == *id) {
                    let next = (self.notes[idx].data.quote_idx + 1) % QUOTES.len();
                    self.notes[idx].data.quote_idx = next;
                    self.notes[idx].data.text = QUOTES[next].to_string();
                    self.notes[idx].data.media_path.clear();
                    self.notes[idx].media = None;
                    save_notes(&self.notes);
                    self.note_draw_one(idx);
                }
                true
            }
            Act::NotePickMedia(id) => {
                pick_media_file(self.ctl, *id);
                true
            }
            Act::NoteClearMedia(id) => {
                if let Some(idx) = self.notes.iter().position(|n| n.data.id == *id) {
                    self.notes[idx].data.media_path.clear();
                    self.notes[idx].media = None;
                    self.notes[idx].data.frameless = false;
                    save_notes(&self.notes);
                    self.note_draw_one(idx);
                }
                true
            }
            Act::NoteFrameless(id) => {
                if let Some(idx) = self.notes.iter().position(|n| n.data.id == *id) {
                    self.notes[idx].data.frameless = !self.notes[idx].data.frameless;
                    save_notes(&self.notes);
                    self.note_draw_one(idx);
                }
                true
            }
            Act::NoteResetRot(id) => {
                if let Some(idx) = self.notes.iter().position(|n| n.data.id == *id) {
                    self.notes[idx].data.rot = 0.0;
                    save_notes(&self.notes);
                    self.note_draw_one(idx);
                }
                true
            }
            Act::NoteResetScale(id) => {
                if let Some(idx) = self.notes.iter().position(|n| n.data.id == *id) {
                    self.notes[idx].data.scale = 1.0;
                    save_notes(&self.notes);
                    self.note_draw_one(idx);
                }
                true
            }
            Act::NoteTop(id, top) => {
                if let Some(idx) = self.notes.iter().position(|n| n.data.id == *id) {
                    self.notes[idx].data.top = *top;
                    if let Ok(ns) = make_surf(&self.g, self.scale, *top) {
                        self.notes[idx].surf = ns;
                    }
                    save_notes(&self.notes);
                    self.note_draw_one(idx);
                }
                true
            }
            Act::NoteDelete(id) => {
                if let Some(idx) = self.notes.iter().position(|n| n.data.id == *id) {
                    self.notes.remove(idx);
                    if self.notes.is_empty() {
                        self.cfg.desk_note = false;
                        self.cfg.save();
                    }
                    save_notes(&self.notes);
                }
                true
            }
            _ => false,
        }
    }

    pub fn note_drop(&mut self, h: isize, files: Vec<String>) -> bool {
        let Some(idx) = self.notes.iter().position(|n| n.surf.hwnd.0 as isize == h) else {
            return false;
        };
        if let Some(path) = files.into_iter().find(|p| is_media_ext(p)) {
            let low = path.to_lowercase();
            if let Some(m) = load_media(&self.g, &path) {
                self.notes[idx].data.media_path = path;
                if low.ends_with(".gif") || low.ends_with(".png") {
                    self.notes[idx].data.frameless = true;
                }
                self.notes[idx].media = Some(m);
                save_notes(&self.notes);
                self.note_draw_one(idx);
                self.anim();
            }
        }
        true
    }

    pub fn note_wheel(&mut self, h: isize, d: i32) -> bool {
        let Some(idx) = self.notes.iter().position(|n| n.surf.hwnd.0 as isize == h) else {
            return false;
        };
        let step = if d > 0 { 1.0 } else { -1.0 };
        let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
        let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
        if shift {
            let mut r = self.notes[idx].data.rot + step * 5.0;
            if r > 180.0 { r -= 360.0; }
            if r < -180.0 { r += 360.0; }
            if r.abs() < 2.5 { r = 0.0; }
            self.notes[idx].data.rot = r;
        } else if ctrl {
            self.notes[idx].data.alpha = (self.notes[idx].data.alpha + step * 0.05).clamp(0.15, 0.95);
        } else {
            self.notes[idx].data.scale = (self.notes[idx].data.scale + step * 0.08).clamp(0.45, 2.4);
        }
        save_notes(&self.notes);
        self.note_draw_one(idx);
        true
    }

    pub fn note_mouse(&mut self, h: isize, what: &str, b: u8, x: i32, y: i32) -> bool {
        let Some(idx) = self.notes.iter().position(|n| n.surf.hwnd.0 as isize == h) else {
            return false;
        };
        let s = self.scale;
        let (lx, ly) = (x as f32 / s, y as f32 / s);
        let (sx, sy) = self.cursor_logical();
        let (bx, by) = self.notes[idx].to_card_local(lx, ly);

        match what {
            "move" => {
                let mode = self.notes[idx].drag_mode;
                match mode {
                    DragMode::Move => {
                        let (mut nx, mut ny) = (sx - self.notes[idx].grab_offset.0, sy - self.notes[idx].grab_offset.1);
                        let (cw, ch) = (self.notes[idx].base_size.0 * self.notes[idx].data.scale, self.notes[idx].base_size.1 * self.notes[idx].data.scale);
                        let alt = unsafe { GetKeyState(VK_MENU.0 as i32) } < 0;
                        if !alt {
                            const SNAP: f32 = 22.0;
                            let mut peers: Vec<(f32, f32, f32, f32)> = self.shelves.iter()
                                .map(|c| (c.at.0, c.at.1, c.size.0, c.size.1))
                                .collect();
                            for l in &self.layers {
                                if l.deep && l.surf.shown.get() && l.size.0 > 10.0 && l.size.1 > 10.0 {
                                    peers.push((l.at.0, l.at.1, l.size.0, l.size.1));
                                }
                            }
                            let (mut left, mut top) = (nx - cw * 0.5, ny - ch * 0.5);
                            let (mut best_dx, mut best_dy) = (SNAP + 1.0, SNAP + 1.0);
                            let (mut snap_l, mut snap_t) = (left, top);
                            for (ox, oy, ow, oh) in peers {
                                for cand in [ox, ox + ow - cw, ox + ow + 16.0, ox - cw - 16.0] {
                                    let d = (left - cand).abs();
                                    if d < best_dx { best_dx = d; snap_l = cand; }
                                }
                                for cand in [oy, oy + oh - ch, oy + oh + 12.0, oy - ch - 12.0] {
                                    let d = (top - cand).abs();
                                    if d < best_dy { best_dy = d; snap_t = cand; }
                                }
                            }
                            if best_dx <= SNAP { left = snap_l; nx = left + cw * 0.5; }
                            if best_dy <= SNAP { top = snap_t; ny = top + ch * 0.5; }
                        }
                        self.notes[idx].moved = true;
                        self.notes[idx].data.at = (nx, ny);
                        let (ww, wh) = self.notes[idx].win_size;
                        let px = self.screen.left + ((nx - ww * 0.5) * s).round() as i32;
                        let py = self.screen.top + ((ny - wh * 0.5) * s).round() as i32;
                        self.notes[idx].surf.shift(px, py);
                        return true;
                    }
                    DragMode::Rotate => {
                        let (cx, cy) = self.notes[idx].data.at;
                        let ang = (sy - cy).atan2(sx - cx).to_degrees();
                        let mut r = self.notes[idx].grab_rot + (ang - self.notes[idx].grab_angle);
                        while r > 180.0 { r -= 360.0; }
                        while r < -180.0 { r += 360.0; }
                        if r.abs() < 3.5 { r = 0.0; }
                        self.notes[idx].data.rot = r;
                        self.notes[idx].moved = true;
                        self.note_draw_one(idx);
                        return true;
                    }
                    DragMode::Resize => {
                        let (cx, cy) = self.notes[idx].data.at;
                        let dist = (sx - cx).hypot(sy - cy).max(20.0);
                        let ns = (self.notes[idx].grab_scale * dist / self.notes[idx].grab_dist.max(20.0)).clamp(0.45, 2.4);
                        self.notes[idx].data.scale = ns;
                        self.notes[idx].moved = true;
                        self.note_draw_one(idx);
                        return true;
                    }
                    DragMode::None => {}
                }
                let prev_hover = self.notes[idx].hover;
                let prev_m = self.notes[idx].mouse_local;
                self.notes[idx].hover = true;
                self.notes[idx].mouse_local = (bx, by);
                if !prev_hover || (prev_m.0 - bx).abs() > 1.0 || (prev_m.1 - by).abs() > 1.0 {
                    self.note_draw_one(idx);
                }
                true
            }
            "leave" => {
                if self.notes[idx].drag_mode != DragMode::None { return true; }
                if self.notes[idx].hover {
                    self.notes[idx].hover = false;
                    self.notes[idx].mouse_local = (-1000.0, -1000.0);
                    self.note_draw_one(idx);
                }
                true
            }
            "down" => {
                let hit = self.notes[idx].hit_at(bx, by);
                self.notes[idx].mouse_local = (bx, by);
                if b == 0 {
                    match hit {
                        Some(NHit::Rotate) => {
                            let (cx, cy) = self.notes[idx].data.at;
                            self.notes[idx].grab_angle = (sy - cy).atan2(sx - cx).to_degrees();
                            self.notes[idx].grab_rot = self.notes[idx].data.rot;
                            self.notes[idx].drag_mode = DragMode::Rotate;
                            self.notes[idx].moved = false;
                            unsafe { SetCapture(self.notes[idx].surf.hwnd); }
                        }
                        Some(NHit::Resize) => {
                            let (cx, cy) = self.notes[idx].data.at;
                            self.notes[idx].grab_dist = (sx - cx).hypot(sy - cy).max(20.0);
                            self.notes[idx].grab_scale = self.notes[idx].data.scale;
                            self.notes[idx].drag_mode = DragMode::Resize;
                            self.notes[idx].moved = false;
                            unsafe { SetCapture(self.notes[idx].surf.hwnd); }
                        }
                        Some(NHit::Drag) | None => {
                            let (cx, cy) = self.notes[idx].data.at;
                            self.notes[idx].grab_offset = (sx - cx, sy - cy);
                            self.notes[idx].drag_mode = DragMode::Move;
                            self.notes[idx].moved = false;
                            unsafe { SetCapture(self.notes[idx].surf.hwnd); }
                        }
                        _ => {}
                    }
                }
                true
            }
            "cancel" => {
                if self.notes[idx].drag_mode != DragMode::None {
                    self.notes[idx].drag_mode = DragMode::None;
                    self.notes[idx].moved = false;
                    unsafe { let _ = ReleaseCapture(); }
                    self.note_draw_one(idx);
                }
                true
            }
            "up" => {
                let mode = self.notes[idx].drag_mode;
                let moved = self.notes[idx].moved;
                self.notes[idx].drag_mode = DragMode::None;
                self.notes[idx].moved = false;
                if mode != DragMode::None {
                    unsafe { let _ = ReleaseCapture(); }
                    if moved {
                        save_notes(&self.notes);
                        self.note_draw_one(idx);
                        return true;
                    }
                }
                let hit = self.notes[idx].hit_at(bx, by);
                let id = self.notes[idx].data.id;
                if b == 0 {
                    match hit {
                        Some(NHit::Edit) => open_editor(self.ctl, id, self.notes[idx].data.text.clone()),
                        Some(NHit::PickMedia) => pick_media_file(self.ctl, id),
                        Some(NHit::NextQuote) => { let _ = self.note_action(&Act::NoteQuote(id)); }
                        Some(NHit::PinTop) => {
                            let next = !self.notes[idx].data.top;
                            let _ = self.note_action(&Act::NoteTop(id, next));
                        }
                        Some(NHit::Close) => { let _ = self.note_action(&Act::NoteDelete(id)); }
                        Some(NHit::Drag) | None => {
                            let dbl = self.notes[idx].last_click.is_some_and(|t| t.elapsed().as_millis() < 420);
                            if dbl {
                                self.notes[idx].last_click = None;
                                if self.notes[idx].media.is_some() {
                                    pick_media_file(self.ctl, id);
                                } else {
                                    open_editor(self.ctl, id, self.notes[idx].data.text.clone());
                                }
                            } else {
                                self.notes[idx].last_click = Some(Instant::now());
                            }
                        }
                        _ => {}
                    }
                } else if b == 1 {
                    let has_m = self.notes[idx].media.is_some();
                    let frameless = self.notes[idx].data.frameless;
                    let is_top = self.notes[idx].data.top;
                    let mut m = vec![
                        mi("新建便利贴", Act::NoteNew),
                        mi("编辑文字内容...", Act::NoteEdit(id)),
                        mi("换一句鼓励语", Act::NoteQuote(id)),
                        mi("选择图片 / GIF 贴纸...", Act::NotePickMedia(id)),
                    ];
                    if has_m {
                        m.push(mi("切回纯文字便利贴", Act::NoteClearMedia(id)));
                        m.push(mi("无边框贴纸模式", Act::NoteFrameless(id)).check(frameless));
                    }
                    m.extend([
                        sep(),
                        mi("重置旋转 (0°)", Act::NoteResetRot(id)),
                        mi("重置大小 (100%)", Act::NoteResetScale(id)),
                        mi("窗口置顶", Act::NoteTop(id, !is_top)).check(is_top),
                        sep(),
                        mi("删除此便利贴", Act::NoteDelete(id)),
                        mi("隐藏全部便利贴", Act::Toggle("desk_note")),
                    ]);
                    self.toggle(popup::Kind::Menu(m), popup::At::Point(sx, sy));
                }
                true
            }
            _ => true,
        }
    }
}
