//! Win32 窗口层：创建、Acrylic 毛玻璃、穿透、几何与可见性。
//!
//! 这一层只回答「窗口在屏幕上是什么形状、能不能被点到」，不回答「画什么」。
//! 与绘制的边界是 `mark_dirty` / `render_and_present` / `apply_geometry`。

use super::*;

use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, InvalidateRect, MONITORINFO, MonitorFromPoint};
use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, GetClassNameW, GetForegroundWindow, GetWindowLongPtrW, IsWindowVisible, LoadCursorW, RegisterClassW, SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos, ShowWindow, SystemParametersInfoW, WNDCLASSW};
use crate::config::{Config, TopmostMode};
use crate::ffi::{AccentPolicy, WinCompAttrData, set_window_composition_attribute};
use crate::consts::*;
use crate::util::*;

/// 矩形逐字段相等。
///
/// `windows-sys` 的 `RECT` 没 derive `PartialEq`，而多显示器那条判据要求的正是
/// 「两块屏的工作区**逐字段**相同」—— 按面积或宽高比相等都不算，
/// 副屏的工作区完全可能与主屏等宽等高但整体偏移。
pub(crate) fn rect_eq(a: &RECT, b: &RECT) -> bool {
    a.left == b.left && a.top == b.top && a.right == b.right && a.bottom == b.bottom
}

/// 取「挂件所在那块屏幕」的工作区与全屏区域。
///
/// **以前这里用 `SystemParametersInfoW(SPI_GETWORKAREA)`，而它返回的是主屏工作区**
/// —— 多显示器下整个基准就是错的：
///
/// * 挂件拖到副屏后，`clamp_keep_visible` 仍按主屏夹取，副屏上的窗口会被夹到主屏的
///   坐标范围内，视觉上就是「窗口自己跳走了」；
/// * 任务栏在副屏时，副屏的可用高度被主屏的值顶替，落位与缩放夹取全错；
/// * 副屏 DPI 与主屏不同时，前面做的 `PER_MONITOR_AWARE_V2` 等于白做 ——
///   DPI 感知是对的，但「按哪块屏」错了。
///
/// 现在按挂件当前位置取所在显示器：`MonitorFromPoint` + `MONITOR_DEFAULTTONEAREST`
/// 表示「离这个点最近的显示器」，点落在所有屏幕之外时也能落到正确的那块
/// （比 `MONITOR_DEFAULTTOPRIMARY` 更适合「被拖到屏外后要按哪块屏夹回去」），
/// 再用 `GetMonitorInfoW` 读它的 `rcWork`（工作区）与 `rcMonitor`（全屏）。
///
/// `--probe` 有一条断言守「夹取所用屏 == 挂件所在屏」，单屏机上它恒真，
/// 所以要接上副屏才是真的在验（见 probe 里的说明）。
pub(crate) fn work_area_at(x: i32, y: i32, w: i32) -> (RECT, RECT) {
    unsafe {
        let hmon = MonitorFromPoint(
            POINT {
                x: x + w / 2,
                y: y + 8,
            },
            MONITOR_DEFAULTTONEAREST,
        );
        let mut mi: MONITORINFO = zeroed();
        mi.cbSize = size_of::<MONITORINFO>() as u32;
        if !hmon.is_null() && GetMonitorInfoW(hmon, &mut mi) != 0 {
            (mi.rcWork, mi.rcMonitor)
        } else {
            // 兜底：取不到显示器信息就退回主屏工作区（老系统 / 异常路径）
            let mut work: RECT = zeroed();
            SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                &mut work as *mut _ as *mut c_void,
                0,
            );
            let full = RECT {
                left: 0,
                top: 0,
                right: work.right.max(1280),
                bottom: work.bottom.max(720),
            };
            (work, full)
        }
    }
}

/// 把窗口尺寸夹进「挂件所在屏」的工作区，并把位置收回可视范围。
///
/// # 尺寸上限就是工作区（这次修的 P1-D）
///
/// 旧实现只夹**下界**（`MIN_W` / `MIN_H`），上界写的是 `wa.right.max(320)` ——
/// 两个毛病叠在一起：
///   * 它拿的是工作区的**绝对右坐标**而不是宽度。副屏在右边时（`wa.left=2560`）
///     「最大宽度」变成 4480，而那块屏只有 1920 宽 —— 夹取形同虚设；
///   * 缩放拖动（`Grab::Edge`）根本不走这里，只夹最小值。于是用户能把窗口
///     拖成 2926px 宽（屏只有 2560），而 `clamp_keep_visible` 只保证 80px
///     可见 ⇒ 右半边永远在屏外，且**立刻写进配置**，下次启动照样出来。
///
/// 超出时**按比例缩**而不是硬砍：硬砍会把版式比例拉歪（横版变竖条），
/// 同比缩至少保住用户调出来的长宽比。
pub(crate) fn clamp_to_work_area(cfg: &mut Config) {
    let (wa, _) = work_area_at(cfg.x, cfg.y, cfg.w);
    let avail_w = (wa.right - wa.left).max(MIN_W);
    let avail_h = (wa.bottom - wa.top).max(MIN_H);
    if cfg.w > avail_w || cfg.h > avail_h {
        let k = (avail_w as f32 / cfg.w.max(1) as f32)
            .min(avail_h as f32 / cfg.h.max(1) as f32);
        cfg.w = ((cfg.w as f32 * k).round() as i32).clamp(MIN_W, avail_w);
        cfg.h = ((cfg.h as f32 * k).round() as i32).clamp(MIN_H, avail_h);
    } else {
        cfg.w = cfg.w.clamp(MIN_W, avail_w);
        cfg.h = cfg.h.clamp(MIN_H, avail_h);
    }
    // 至少留 80px 在屏幕内，避免用户把窗口拖到找不回来的地方
    let (x, y) = clamp_keep_visible(cfg.x, cfg.y, cfg.w);
    cfg.x = x;
    cfg.y = y;
}

/// 当前窗口能长到的最大尺寸（工作区大小）。缩放拖动与 `clamp_to_work_area`
/// 共用这一份判据，免得「拖的时候能到 3000、重启后被夹回 2560」这种两套标准。
pub(crate) fn resize_limits(cfg: &Config) -> (i32, i32) {
    let (wa, _) = work_area_at(cfg.x, cfg.y, cfg.w);
    (
        (wa.right - wa.left).max(MIN_W),
        (wa.bottom - wa.top).max(MIN_H),
    )
}

/// 这个窗口所在显示器的 DPI **百分比**（100 = 100%）。
///
/// `GetDpiForWindow` 返回的是 96 基准的原始值（150% 屏 = 144），
/// 经 `ffi::dpi_pct` 换成百分数 —— `cfg.dpi` 用的就是百分数。
/// 拿不到就退回 96（= 100%，等价于「不缩放」，与旧行为一致）。
pub(crate) fn window_dpi(hwnd: HWND) -> i32 {
    if hwnd.is_null() {
        return 100;
    }
    crate::ffi::dpi_pct(crate::ffi::dpi_for_window(hwnd).unwrap_or(96))
}

// ---------------------------------------------------------------- 建窗

pub(crate) unsafe fn create_panel(a: &App) -> Option<HWND> {
    let cls = wide(PANEL_CLASS);
    let mut wc: WNDCLASSW = zeroed();
    wc.style = CS_HREDRAW | CS_VREDRAW;
    wc.lpfnWndProc = Some(panel_proc);
    wc.hInstance = a.hinst;
    wc.hCursor = LoadCursorW(null_mut(), IDC_ARROW_RES);
    // 关键：不给背景刷。底板窗口必须「什么都不画」，
    // 否则 GDI 会把 DWM 的毛玻璃糊掉。
    wc.hbrBackground = null_mut();
    wc.lpszClassName = cls.as_ptr();
    RegisterClassW(&wc);

    let title = wide("DeskGeyan");
    let ex = WS_EX_TOOLWINDOW
        | WS_EX_NOACTIVATE
        | WS_EX_TRANSPARENT
        | if desired_topmost(a) { WS_EX_TOPMOST } else { 0 };
    let h = CreateWindowExW(
        ex,
        cls.as_ptr(),
        title.as_ptr(),
        WS_POPUP | WS_VISIBLE,
        a.cfg.x,
        a.cfg.y,
        a.cfg.w,
        a.cfg.h,
        null_mut(),
        null_mut(),
        a.hinst,
        null(),
    );
    if h.is_null() {
        return None;
    }
    // Win11 圆角。失败也无所谓（Win10 没有这个属性）
    let round = DWMWCP_ROUND;
    DwmSetWindowAttribute(
        h,
        DWMWA_WINDOW_CORNER_PREFERENCE as u32,
        &round as *const _ as *const c_void,
        std::mem::size_of::<i32>() as u32,
    );
    Some(h)
}

pub(crate) unsafe fn create_text(a: &App) -> Option<HWND> {
    let cls = wide(TEXT_CLASS);
    let mut wc: WNDCLASSW = zeroed();
    wc.style = 0;
    wc.lpfnWndProc = Some(text_proc);
    wc.hInstance = a.hinst;
    wc.hCursor = LoadCursorW(null_mut(), IDC_ARROW_RES);
    wc.hbrBackground = null_mut();
    wc.lpszClassName = cls.as_ptr();
    RegisterClassW(&wc);

    let title = wide("DeskGeyanText");
    let ex = WS_EX_TOOLWINDOW
        | WS_EX_NOACTIVATE
        | WS_EX_LAYERED
        | WS_EX_TRANSPARENT
        | if desired_topmost(a) { WS_EX_TOPMOST } else { 0 };
    let h = CreateWindowExW(
        // WS_EX_TRANSPARENT 在文字窗口上是**恒定**的：它永远只负责显示，
        // 鼠标一律交给下面的底板窗口处理，绝无可能挡住用户的点击。
        ex,
        cls.as_ptr(),
        title.as_ptr(),
        WS_POPUP | WS_VISIBLE,
        a.cfg.x,
        a.cfg.y,
        a.cfg.w,
        a.cfg.h,
        null_mut(),
        null_mut(),
        a.hinst,
        null(),
    );
    if h.is_null() {
        None
    } else {
        Some(h)
    }
}

fn window_class(h: HWND) -> String {
    let mut buf = [0u16; 64];
    let n = unsafe { GetClassNameW(h, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// 前台是不是「桌面 / 任务栏」这类不属于任何应用窗口的表面。
///
/// 判据只认几个稳定的 shell 类名，不猜进程名 —— 猜错会把用户正在用的窗口
/// 当成桌面，挂件在「仅桌面」模式下就会一直压着它。
fn is_desktop_surface(h: HWND) -> bool {
    if h.is_null() {
        return true;
    }
    matches!(
        window_class(h).as_str(),
        "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
    )
}

/// 「仅桌面」模式下，当前是否有普通应用窗口在前台。
///
/// 本程序自己的窗口（挂件 / 岛 / 托盘菜单属主 / 设置面板）**不算** ——
/// 用户按 `Ctrl+Alt+O` 调设置时，挂件要留在设置面板上方，才能一边改一边看效果。
pub(crate) fn foreground_is_app_window(a: &App) -> bool {
    let fg = unsafe { GetForegroundWindow() };
    if fg.is_null() || is_desktop_surface(fg) {
        return false;
    }
    let cfg = a.config.hwnd_handle();
    if fg == a.panel || fg == a.text || fg == a.menu_host || fg == a.island.hwnd || fg == cfg {
        return false;
    }
    true
}

/// 当前配置下挂件「应该」在不在 TOPMOST 带里。
///
/// 这是三态语义的唯一出口：创建窗口、热键切换、托盘菜单、2 秒守卫都读它。
pub(crate) fn desired_topmost(a: &App) -> bool {
    match a.cfg.topmost {
        TopmostMode::Always => true,
        TopmostMode::DesktopOnly => !foreground_is_app_window(a),
        TopmostMode::Off => false,
    }
}

/// 底板窗口在文字窗口**下面**紧贴一层
pub(crate) fn raise_pair(a: &App, topmost: bool) {
    unsafe {
        let after = if topmost {
            HWND_TOPMOST as *mut c_void
        } else {
            HWND_NOTOPMOST as *mut c_void
        };
        SetWindowPos(
            a.panel,
            after,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
        );
        SetWindowPos(
            a.text,
            after,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
        );
        // 把底板压到文字下面（hWndInsertAfter 之后的窗口在 z 序里更靠下）
        SetWindowPos(
            a.panel,
            a.text,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
    // 灵动岛是**另一个窗口**，它不在这一对里。TOPMOST 组内后设置者在上，
    // 不补这一步格言会把它压下去。规则：岛恒在格言之上（信息层 > 内容层）。
    crate::island::raise(a, topmost);
}

pub(crate) fn apply_topmost(a: &mut App) {
    let topmost = desired_topmost(a);
    a.topmost_active = topmost;
    raise_pair(a, topmost);
}

/// 置顶保活间隔。`WS_EX_TOPMOST` 只保证窗口属于置顶带，
/// 后设置的置顶窗口仍然可以压在它上面；因此需要低频重新提到带顶。
const TOPMOST_CHECK_EVERY: std::time::Duration = std::time::Duration::from_secs(2);

/// 低频把「总在最前」重新落到真实 z 序上。
///
/// 只在用户要求置顶且窗口可见时调用。`SetWindowPos` 不移动、不改尺寸、
/// 不抢焦点，成本远低于一帧重绘。
pub(crate) fn topmost_guard(a: &mut App, now: std::time::Instant) {
    // 托盘菜单是另一个 TOPMOST 属主窗口；菜单开着时别把它压下去。
    if !a.menu_host.is_null() && unsafe { IsWindowVisible(a.menu_host) } != 0 {
        return;
    }
    let want = desired_topmost(a);
    let changed = want != a.topmost_active;
    // 降层只需要做一次；升层/保活才需要按 2 秒节拍反复校正。
    // 每拍都 SetWindowPos 会在「仅桌面」且用户正在用别的窗口时白烧 CPU。
    if !changed && (!want || now.duration_since(a.topmost_last) < TOPMOST_CHECK_EVERY) {
        return;
    }
    a.topmost_last = now;
    a.topmost_active = want;
    raise_pair(a, want);
}

// ---------------------------------------------------------------- 毛玻璃

pub(crate) fn set_accent(hwnd: HWND, state: i32, alpha: u8) -> bool {
    let policy = AccentPolicy {
        accent_state: state,
        accent_flags: 0,
        // 0xAABBGGRR：最高字节就是毛玻璃浓度
        gradient_color: ((alpha as u32) << 24)
            | (PANEL_B << 16)
            | (PANEL_G << 8)
            | PANEL_R,
        animation_id: 0,
    };
    let data = WinCompAttrData {
        attribute: WCA_ACCENT_POLICY,
        data: &policy as *const _ as *const c_void,
        size_of_data: std::mem::size_of::<AccentPolicy>(),
    };
    set_window_composition_attribute(hwnd, &data)
}

/// 底板可见性 + 毛玻璃浓度。同时决定底板是否需要「自绘实心」（降级路径）。
pub(crate) fn apply_glass(a: &mut App) {
    let show = a.should_show_panel();
    if !show {
        if a.glass == Glass::Acrylic {
            set_accent(a.panel, ACCENT_DISABLED, 0);
        }
        unsafe { ShowWindow(a.panel, SW_HIDE) };
        return;
    }

    let alpha = a.panel_alpha();
    if a.glass == Glass::Acrylic {
        // 短路求值：Acrylic(4) 不行才退 BlurBehind(3)
        let ok = set_accent(a.panel, ACCENT_ENABLE_ACRYLICBLURBEHIND, alpha)
            || set_accent(a.panel, ACCENT_ENABLE_BLURBEHIND, alpha);
        if ok {
            a.accent_ok = true;
        } else {
            a.accent_ok = false;
            // 老系统：退化为整窗 alpha + 自绘实心底板
            a.glass = Glass::Layered;
            let ex = unsafe { GetWindowLongPtrW(a.panel, GWL_EXSTYLE) } as u32;
            unsafe {
                SetWindowLongPtrW(a.panel, GWL_EXSTYLE, (ex | WS_EX_LAYERED) as isize);
                SetWindowPos(
                    a.panel,
                    null_mut(),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                );
                windows_sys::Win32::UI::WindowsAndMessaging::SetLayeredWindowAttributes(
                    a.panel,
                    0,
                    alpha,
                    LWA_ALPHA,
                );
            }
        }
    } else {
        unsafe { SetLayeredWindowAttributes(a.panel, 0, alpha, LWA_ALPHA) };
    }
    unsafe {
        ShowWindow(a.panel, SW_SHOWNOACTIVATE);
        InvalidateRect(a.panel, null(), 0);
    }
}

// ---------------------------------------------------------------- 模式 / 穿透

/// 切换「鼠标能否落到挂件上」。**操作的是底板窗口自己的 `WS_EX_TRANSPARENT`。**
///
/// 这一位与 `panel_proc` 里 `WM_NCHITTEST` 返回 `HTTRANSPARENT` 是**两条独立的机制**，
/// 本项目两件事都做：样式位让命中测试阶段就跳过窗口，`HTTRANSPARENT` 兜住
/// 「消息已经派发到我们头上」的情况。`--clicktest` 用真实光标验的是**行为**
/// （数我们自己的窗口收到几条鼠标移动），不是这两个属性写没写。
fn set_panel_click_through(a: &App, on: bool) {
    unsafe {
        let ex = GetWindowLongPtrW(a.panel, GWL_EXSTYLE) as u32;
        let nw = if on {
            ex | WS_EX_TRANSPARENT
        } else {
            ex & !WS_EX_TRANSPARENT
        };
        if nw != ex {
            SetWindowLongPtrW(a.panel, GWL_EXSTYLE, nw as isize);
            SetWindowPos(
                a.panel,
                null_mut(),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
    }
}

pub(crate) fn apply_mode(a: &mut App) {
    // 布局模式必须能点得到：临时关掉穿透，底板当拖拽把手
    set_panel_click_through(a, !a.cfg.layout_mode);
    // 窗口尺寸可能变了，把时间日期块重新夹一次，别让它跑出可视区
    normalize_clock_offset(a);
    apply_glass(a);
    apply_topmost(a);
    render_and_present(a);
    a.cfg.save();
}

pub(crate) fn set_visible(a: &mut App, on: bool) {
    a.cfg.visible = on;
    // 手动切换 = 用户意图，永远压过「全屏自动隐藏」：清零记账位，
    // 否则退出全屏时会弹回用户刚刚亲手关掉的窗口（或重复 ShowWindow）。
    a.fs_hidden = false;
    unsafe {
        if on {
            if a.should_show_panel() {
                ShowWindow(a.panel, SW_SHOWNOACTIVATE);
            }
            ShowWindow(a.text, SW_SHOWNOACTIVATE);
            render_and_present(a);
        } else {
            ShowWindow(a.text, SW_HIDE);
            ShowWindow(a.panel, SW_HIDE);
        }
    }
    a.cfg.save();
}

/// 记下「窗口该去哪」，并按节拍把它落到窗口上 —— 移动布局的最优路径。
///
/// 位置变化不影响任何一个像素：掩码、合成、预乘结果都和窗口在哪无关。
/// 所以「挪」这件事的全部工作就是**改窗口位置**，一次内容提交都不该发生。
/// 旧实现在每个 `WM_MOVE` 里跑一遍整帧重绘（~800µs）＋上屏，
/// 这些工作对「位置变了」这件事毫无贡献。
pub(crate) fn request_move(a: &mut App, x: i32, y: i32) {
    a.cfg.x = x;
    a.cfg.y = y;
    apply_geometry(a, false, false);
}

/// 把 `cfg` 里的几何落到窗口上。**拖动路径上唯二的两处窗口调用就在这里面**，
/// 务必别在这儿加东西。
///
/// * `resize`：要不要连尺寸一起落。缩放走它，移动不走（`SWP_NOSIZE`）。
/// * `force`：无视节拍立刻落。松手收尾必须带上 —— 那一下的位置就是最终位置。
///
/// 底板一律 `SetWindowPos`（毛玻璃由 DWM 按新位置重算，没别的做法）。
/// 文字层分两种：
/// * **只挪位置** → `UpdateLayeredWindow`。实测 ~91µs，比 `SetWindowPos` 的
///   ~206µs 快一倍多（理由见 `MoveWay`）。
/// * **要改尺寸** → **这一拍什么都不做**，交给下一帧的 `present`。
///
/// # 为什么改尺寸时不能先 `SetWindowPos` 文字层
///
/// 分层窗口的像素归 DWM 持有，`SetWindowPos` 只能改**窗口**尺寸，改不了
/// 那块表面 —— 于是从「改尺寸」到「下一帧画好」之间的那 8~40ms 里，
/// 窗口已经是新尺寸、内容还是旧尺寸：新露出来的区域是空的，超出新边界的
/// 部分被裁掉。用户看到的就是「一拖文字先没了」（老板报的就是这个）。
///
/// `UpdateLayeredWindow` 是**位置 + 尺寸 + 内容一起提交**的，所以正确顺序是
/// 「先算好这一帧，再一次性交上去」—— 文字层永远不会出现「尺寸和内容对不上」
/// 的中间态，代价只是拖动期间文字比边框慢一个 8ms 节拍（肉眼几乎不可见）。
pub(crate) fn apply_geometry(a: &mut App, resize: bool, force: bool) {
    if !force && a.last_move.elapsed().as_millis() < a.move_throttle {
        return;
    }
    let (x, y, w, h) = (a.cfg.x, a.cfg.y, a.cfg.w, a.cfg.h);
    let (dw, dh) = if resize { (w, h) } else { (0, 0) };
    let mut flags = SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER;
    if !resize {
        flags |= SWP_NOSIZE;
    }
    unsafe {
        // 纯文字模式下底板是藏着的，但**仍然要挪**：一进布局模式它就要显形，
        // 位置这时候不跟上，它就会从上一处「飞」过来。
        SetWindowPos(a.panel, null_mut(), x, y, dw, dh, flags);
        match a.move_way {
            MoveWay::Swp => {
                // 只给 `--dragbench` 做 A/B：这条路会有上面说的「尺寸先变、
                // 内容后到」的中间态，生产默认不走它。
                SetWindowPos(a.text, null_mut(), x, y, dw, dh, flags);
            }
            MoveWay::Ulw => {
                if !resize {
                    let hwnd = a.text;
                    a.frame.present(hwnd, x, y);
                } else if a.frame.w == w && a.frame.h == h {
                    // 帧缓冲**已经**就是目标尺寸（典型场景：只是挪位置、
                    // 或上一帧刚按这个尺寸画过）⇒ 位置和尺寸可以一起提交，
                    // 内容与窗口尺寸天然一致，不会出现「窗口变大、字还在原位」。
                    // 只有「帧缓冲尺寸 ≠ 目标尺寸」时才是真的要先重画，
                    // 那种情况留给下一帧的 `present`（见上文）。
                    let hwnd = a.text;
                    a.frame.present(hwnd, x, y);
                }
            }
        }
    }
    a.last_move = std::time::Instant::now();
}

/// 应用一次缩放：位置和尺寸都按节拍落到窗口上（边框一样跟手，只是落在 8ms 的
/// 格子上），内容重绘另走重绘节流 —— 尺寸变了必须重画，但没必要每条鼠标消息都画。
///
/// # 为什么 `normalize_clock_offset` 留到出帧那一步
///
/// 它要 `layout_clock`（两次文字度量 + 两次 `SelectObject`，约 700µs），
/// 而 1000Hz 鼠标一条消息的预算总共才 1000µs —— 每条都夹一次就直接超支，
/// `--perf` 实测缩放拖动 1156µs/条就是这么来的。
///
/// 夹取是**幂等且不必即时**的：它只保证「时间日期块不会留在被裁掉的区域里」，
/// 而用户看到这个结果是在下一帧（`render_if_due` 已经按 8ms 节流）。
/// 所以这里只标脏，把夹取并进出帧路径：拖动期间时钟块允许暂时越界一帧，
/// 松手时 `render_if_due(force=true)` 一定夹到最终位置。
pub(crate) fn apply_resize(a: &mut App, x: i32, y: i32, w: i32, h: i32) {
    let resized = w != a.cfg.w || h != a.cfg.h;
    a.cfg.x = x;
    a.cfg.y = y;
    a.cfg.w = w;
    a.cfg.h = h;
    if resized {
        // 跑马灯一条要走多远由宽度决定，宽度变了得重新夹一次偏移，
        // 否则时间日期块会留在已经被裁掉的区域里。
        // 夹取本身并进 `render_and_present`（见那儿的第一行），这里只标脏。
        mark_dirty(a);
    }
    apply_geometry(a, true, false);
    render_if_due(a, false);
}
