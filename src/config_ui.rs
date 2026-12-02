//! 设置面板：一个**普通的、可点击的**顶层窗口，把所有可调项集中到一处。
//!
//! # 为什么需要它
//!
//! 挂件本体是鼠标穿透的（`WS_EX_TRANSPARENT` + 逐像素 alpha），点不到；
//! 于是过去所有配置只能从托盘右键菜单里改。菜单能用，但有两个天然的毛病：
//!
//! 1. **看不见当前值。** 只能一项项点开子菜单去看勾选态 —— 想调个字号要开四层菜单，
//!    还不知道自己现在是多少。
//! 2. **字体只能在 7 个内置预设里循环。** 想用系统里任何一个别的中文字体
//!    （思源宋体 / 霞鹜文楷 / 等线 / 寒蝉…）过去只能手改 `config.ini` 的 `font=` 键，
//!    而且改错了不会有任何提示（GDI 的 `CreateFontW` 对不存在的字体名**静默回退**
//!    成默认字体，画出来一片「不是你要的字体」）。
//!
//! 所以这里有这个窗口：一屏看全所有配置项，改一项立刻生效，字体从系统字体列表里选。
//! 现在它是**配置的唯一入口**——托盘菜单已不再重复列任何设置项，只留高频操作
//! （显示/隐藏、换句、收藏、重载、归位、退出）。
//!
//! # 三条硬约定
//!
//! 1. **一切改动都走 `app::on_menu()`。** 面板上的控件只做两件事：把命令码发出去、
//!    把 `cfg` 里的当前值读回来显示。**不在面板里自己改 `cfg`** —— 改一个设置除了
//!    赋值还要 `save()` / 重建字体 / `apply_mode()` / 重绘，漏一步就是一个
//!    「改了没反应」的 bug。托盘菜单和面板共用 `on_menu` 那一个 `match`，
//!    语义全 crate 只有一份定义。
//! 2. **只列「真的含汉字」的字体。** 挂件画的是中文格言和「2026年10月14日 星期三」，
//!    一个只有拉丁字形的字体选上去只会让整块内容变成豆腐块（□□□）而不报错。
//!    判据不能靠字体名猜 —— 走 `GetGlyphIndicesW` 逐字查字形索引，返回 `0xFFFF`
//!    就是没有这个字形（见 `font_has_cjk`）。
//! 3. **控件状态从 `cfg` 回读，不靠控件自己记。** 单选按钮的互斥、复选框的勾选态，
//!    每次改完都由 `refresh_widgets()` 按 `cfg` 重写一遍。这样面板显示的永远等于
//!    真实状态（比如切到竖版后动效会降级，面板里那个「跑马灯」立刻置灰），
//!    也**不依赖** BUTTON 类那套「靠 WS_GROUP 找同组兄弟」的隐式行为。
//!
//! # 表格即规格
//!
//! 设置区的布局不存在「手写坐标」：`table()` 里一行一个控件，写清「叫什么、占几格、
//! 点击发哪条命令」，`slots()` 按 6 格一行自动折行算出每个控件的矩形。
//! 想加一个配置项，就是往表里加一行 —— 布局、创建、刷新、自检覆盖全自动跟上。
//! 列表是 **owner-draw** 的：每个字体名用它**自己**的字形渲染 —— 这是字体选择器
//! 唯一真正有用的形态，光看「SimSun」这几个字母分不出宋体长什么样。

use std::mem::{size_of, zeroed};
use std::sync::atomic::{AtomicBool, Ordering};
use std::ptr::{null, null_mut};

use crate::app::window_dpi;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateCompatibleDC, CreateSolidBrush, DeleteDC, DeleteObject, EndPaint,
    EnumFontFamiliesExW, ETO_CLIPPED, ExtTextOutW, FillRect, FrameRect, GetDC, GetGlyphIndicesW,
    GetMonitorInfoW, GetSysColor, GetTextExtentPoint32W, GetTextMetricsW, InvalidateRect,
    MapWindowPoints, MonitorFromWindow,
    MonitorFromPoint, ReleaseDC, SelectObject, SetBkColor, SetBkMode, SetTextColor, COLOR_GRAYTEXT,
    COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, COLOR_WINDOW, COLOR_WINDOWTEXT, HBRUSH, HDC, HFONT,
    HGDIOBJ, LOGFONTW, MONITORINFO, PAINTSTRUCT, TEXTMETRICW,
};
use windows_sys::Win32::UI::Controls::{
    SetScrollInfo, BST_CHECKED, DRAWITEMSTRUCT, MEASUREITEMSTRUCT, ODS_DISABLED, ODS_SELECTED,
    ODT_LISTBOX,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, IsWindowEnabled, SetFocus};
use windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, BringWindowToTop, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyWindow, GetClientRect,
    GetCursorPos, GetForegroundWindow, GetSystemMetrics, GetWindowRect, GetWindowTextW,
    IsWindow, LoadCursorW,
    MoveWindow, RegisterClassW, SendMessageW, SetForegroundWindow, SetWindowPos,
    SetWindowTextW, ShowWindow, WNDCLASSW, HICON,
    // 控件专用常量（consts 未收录）仍走 windows_sys，单一来源：
    BM_CLICK, BM_GETCHECK, BM_SETCHECK, BN_CLICKED, BS_AUTOCHECKBOX,
    BS_AUTORADIOBUTTON, BS_DEFPUSHBUTTON, BS_PUSHBUTTON, LBN_SELCHANGE, LB_ADDSTRING,
    LB_GETCURSEL, LB_SETCURSEL, LB_SETITEMHEIGHT, LBS_HASSTRINGS, LBS_NOINTEGRALHEIGHT,
    LBS_NOTIFY, LBS_OWNERDRAWFIXED, SM_CXSCREEN, SM_CYSCREEN, SW_RESTORE, SW_SHOW,
    SCROLLINFO, SIF_DISABLENOSCROLL, SIF_PAGE, SIF_POS, SIF_RANGE, SB_BOTTOM, SB_LINEDOWN, SB_LINEUP,
    SB_PAGEDOWN, SB_PAGEUP, SB_THUMBPOSITION, SB_THUMBTRACK, SB_TOP, SB_VERT,
    WM_COMMAND, WM_CREATE, WM_MOUSEWHEEL, WM_VSCROLL,
    WM_CTLCOLORSTATIC, WM_DRAWITEM, WM_GETMINMAXINFO, WM_MEASUREITEM,
    WM_SETFONT, WM_SETICON, WS_EX_APPWINDOW, WS_EX_CLIENTEDGE,
    WS_OVERLAPPEDWINDOW, WS_VSCROLL,
    // 与 crate::consts 重叠的标量（SW_HIDE/SWP_*/WM_CLOSE/WM_DESTROY/WM_DPICHANGED/
    // WM_PAINT/WM_SIZE/WS_CHILD/WS_VISIBLE）已移除，统一由 `use crate::consts::*`
    // 提供（审查 P2-E），与 app/* 同一来源。
};

use crate::app::{
    on_menu, App, MI_ANIM_BASE, MI_AUTOHIDE, MI_AUTOSTART, MI_CLOCK, MI_CLOCK_DOWN, MI_CLOCK_RESET,
    MI_CLOCK_UP, MI_COLOR, MI_DATE, MI_DATE_COLOR, MI_FAV, MI_GLASS, MI_LAYOUT, MI_NEXT, MI_OP_DOWN,
    MI_OP_UP, MI_ORIENT_BASE, MI_PAUSE, MI_FAV_ONLY, MI_PREV, MI_QUOTE, MI_QUOTE_COLOR,
    MI_QUOTE_DOWN, MI_QUOTE_UP, MI_RELOAD, MI_RESET, MI_SCALE_DOWN, MI_SCALE_UP, MI_SECONDS,
    MI_SHADOW, MI_SHRINK_FIT, MI_SPACING_DOWN, MI_SPACING_UP, MI_SPEED_DOWN, MI_SPEED_UP,
    MI_TEXT, MI_TOGGLE, MI_TOPMOST_ALWAYS, MI_TOPMOST_DESKTOP, MI_TOPMOST_OFF, MI_VSTYLE_BASE,
    MI_ISLAND, MI_ISLAND_UNREAD, MI_DESK_FIT,
    MI_ISLAND_ACCENT_COLOR, MI_ISLAND_BODY_COLOR, MI_ISLAND_DOT_COLOR, MI_ISLAND_H_DOWN,
    MI_ISLAND_H_UP, MI_ISLAND_PEEK_DOWN, MI_ISLAND_PEEK_UP,
    MI_ISLAND_ITEM_BASE, MI_ISLAND_KEEP, MI_ISLAND_OP_DOWN, MI_ISLAND_OP_UP,
    MI_ISLAND_ROT_DOWN, MI_ISLAND_ROT_UP, MI_ISLAND_W_DOWN, MI_ISLAND_W_UP,
};
use crate::config::{self, Anim, Mode, Orient, TopmostMode, VStyle, FONT_PRESETS};
use crate::consts::*;
use crate::gfx;
use crate::util::{fmt_color, trace, wide};

// ---------------------------------------------------------------- 尺寸与 id

/// 窗口类名
const CFG_CLASS: &str = "DeskGeyanConfig";
/// 左列（字体列表 / 恢复默认字体）的控件 id
const ID_FONT_LIST: i32 = 1001;
const ID_BTN_FONT_DEFAULT: i32 = 1002;
/// 「切到另一页」的按钮（左列，与「恢复默认字体」同一行）
const ID_BTN_PAGE: i32 = 1004;
/// 设置区控件的 id 从这里起按表格顺序自增。
/// 它们和 `MI_*` 命令码是两码事：id 只用来在 `WM_COMMAND` 里找回「是哪个控件」，
/// 而「点击要干什么」由 `Ctl.cmd` 决定。
const ID_SETTINGS_BASE: i32 = 2000;

/// 下面这些尺寸**全部是逻辑像素**（96 dpi 基准）。
///
/// 面板是 per-monitor DPI aware 进程里的普通窗口：从 100% 屏拖到 150% 屏时，
/// 系统**不会**替我们放大任何东西（不做 DPI 虚拟化），字号 / 行高 / 间距若还是
/// 同一批物理像素，整个界面就会缩成一小块挤在左上角。
///
/// 所以换算只在两处发生，中间一律逻辑值：
///   * 进来：客户区尺寸 ÷ `scale()`（见 `slots`）；
///   * 出去：矩形 / 字号 × `scale()`（见 `ConfigUi::sp`）。
///
/// 这样「加一行设置」仍然只是往 `table()` 里加一行，不必去想 DPI。
const PAD: i32 = 14;
const GAP: i32 = 10;
/// 左列宽度（字体列表 + 预览）
const LIST_W: i32 = 340;
/// 设置区行高 / 分组标题高度
const ROW_H: i32 = 28;
const SEC_H: i32 = 20;
/// 分组标题与上一行之间的间隙。默认客户区只有 664 逻辑像素，而表格需求
/// 是 685 —— 6 个分组各收 4px 正好把最后一行救回可视区，默认状态不必滚动。
const SEC_GAP: i32 = 2;
/// 控件比行高矮一点，垂直居中
const CTL_INSET_Y: i32 = 3;
/// 数值行内部：标签 / [−] / 值 / [+]
const NUM_LABEL_W: i32 = 74;
const NUM_STEP_W: i32 = 26;
const NUM_VAL_W: i32 = 54;
/// 颜色行内部：色块宽度 / 色块与名称的间隙 / 「改」按钮宽度
const COLOR_SWATCH_W: i32 = 16;
const COLOR_SWATCH_GAP: i32 = 4;
const COLOR_BTN_W: i32 = 40;
/// 设置区一行 = 6 格
const UNITS: i32 = 6;
/// 列表每行高度（逻辑像素，96dpi 基准）
const ITEM_H: i32 = 26;
/// 列表里每个字体名用它自己的字号渲染
const ITEM_PX: i32 = 18;
/// 预览区字号（逻辑像素）
const PREVIEW_PX: i32 = 26;
/// 界面字体字号（逻辑像素）
const UI_FONT_PX: i32 = 15;
/// 预览区高度
const PREVIEW_H: i32 = 120;
const BTN_H: i32 = 28;
const BTN_W_FONT_DEFAULT: i32 = 200;
const CLIENT_W: i32 = 800;
/// 默认客户区高度。表格需求（当前约 661px）必须放得下，所以分组间距
/// 从 6 收到 2；否则一打开就出现滚动条，或者最后一行被静默切掉。
/// 704 在 1080p、150% 下会被工作区限高，反而破坏跨屏等比，因此不再加大。
const CLIENT_H: i32 = 664;
/// 窗口**最小客户区**尺寸：比这个小，设置区就会排不下（最后一行被切掉，
/// 数值行的 `[+]` 也会被挤出行外）—— 与其让用户看到半截界面，不如不许缩到那么小。
///
/// 这两个数是客户区尺寸，`WM_GETMINMAXINFO` 里必须经 `AdjustWindowRectEx`
/// 换成窗口尺寸再交出去，否则标题栏和边框等于从客户区里白扣。
///
/// **往 `table()` 里加行之后一定要跑 `--selftest`**：断言会报出
/// 「需要 Npx / 常量 Mpx」，把这里顶上去。
const MIN_TRACK_W: i32 = 780;
/// 最小客户区高度。**加一行设置就要同步它** —— `--selftest` 的
/// 「控件清单（表格即规格）」会算 `plan_min_height()` 并报余量，
/// 排不下就是红的（面板没有滚动条，最后一行会被静默切掉）。
///
/// 660 = 加灵动岛两行之后的需求 657 向上取整；竖排形态再占一行（+28），
/// 取 688。实际值由 `--selftest` 的余量断言校准，不要手算后就不再跑它。
const MIN_TRACK_H: i32 = 688;

/// 判「字体含不含汉字」用的样本字。挑的都是最常用的字：一个字体连「永」
/// （CJK 覆盖率的事实标准测试字）都没有，挂件上的中文必然糊成豆腐。
const CJK_SAMPLE: &str = "永格时日";

/// 预览区的三行样例。`big` = 用预览字号（大），否则用界面字号（小）。
///
/// **绘制和自检读的是同一份常量**：分头写就会出现「断言量的是甲、画的是乙」——
/// 那种断言绿得毫无意义（这正是「写了两份实现必然走偏」在测试里的样子）。
/// 预览框的宽度是固定的 340px，所以这些句子必须真的放得下；
/// `preview_overflow()` 就是拿这份常量去量的。
const PREVIEW_LINES: [(&str, bool); 3] = [
    ("慢慢来，比较快。", true),
    ("千里之行，始于足下。", true),
    ("12:34:56 · 2026年10月14日 星期三", false),
];

// ---------------------------------------------------------------- 状态

/// 设置面板的两页。
///
/// # 为什么必须分页（而不是新增一节）
///
/// 面板是**一页到底、没有滚动条**的：`MIN_TRACK_H` 就是「整张表刚好放得下」的
/// 高度。往 `table()` 里加一整节灵动岛设置（约 5 行 + 分组标题）要多 160px，
/// 面板会长到 820px —— 768 高的屏（可用约 728）直接放不下，最后一行被切掉，
/// 而且不报错、不崩，只能靠肉眼发现。
///
/// 分页把「高度预算」这件事彻底解决：每页各自排，取最高的一页当常量。
/// 代价是多一次点击才能看到岛的设置，换来的是小屏不会截断。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    /// 格言挂件的设置（原来的全部内容）
    Widget,
    /// 灵动岛的设置
    Island,
}

impl Page {
    /// 两页，按切换顺序
    pub const ALL: [Page; 2] = [Page::Widget, Page::Island];

    pub fn other(self) -> Page {
        match self {
            Page::Widget => Page::Island,
            Page::Island => Page::Widget,
        }
    }

    /// 切换按钮上的字：写的是「点一下会去哪」，不是「现在在哪」。
    fn switch_label(self) -> &'static str {
        match self {
            Page::Widget => "灵动岛设置 ›",
            Page::Island => "‹ 挂件设置",
        }
    }
}

/// 一个控件（或一块自己画的内容）在面板里的角色。
///
/// 只区分「怎么建、怎么刷新、点了算什么」这三件事 —— 具体改哪个配置项由 `Ctl.cmd`
/// （`app::MI_*`）决定，不在这里展开。否则每加一个配置项就要动一次这个枚举。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    /// 分组标题：不是控件，自己在 `paint` 里画
    Sec,
    /// 复选框
    Check,
    /// 单选按钮
    Radio,
    /// 数值行的「−」
    NumDown,
    /// 数值行的「+」
    NumUp,
    /// 数值行的值（只显示）
    NumVal,
    /// 数值行 / 颜色行的标签（只显示）
    Label,
    /// 颜色行的名称（只显示）
    ColorName,
    /// 颜色行的色块（自己在 `paint` 里画）
    ColorSwatch,
    /// 颜色行的「改」
    ColorNext,
    /// 动作按钮（和菜单里那一条一模一样）
    Menu,
    /// 「关闭」
    Close,
}

impl Role {
    /// 点一下会发命令的角色。自检按这个集合决定「哪些控件必须点到」。
    fn interactive(self) -> bool {
        matches!(
            self,
            Role::Check
                | Role::Radio
                | Role::NumDown
                | Role::NumUp
                | Role::ColorNext
                | Role::Menu
        )
    }
}

/// 表格里的一行。
struct W {
    role: Role,
    /// 点击时发出的命令（`app::on_menu` 的 `MI_*`）。同时决定「读哪个值来显示」。
    cmd: u32,
    /// 数值行的「+」命令。写死成对的两个码，不做 `cmd ± 1` 这种算术 ——
    /// 算术依赖「同一行两条命令的码是相邻的」这个约定，而那个约定没有任何东西守着。
    cmd2: u32,
    text: &'static str,
    /// 占几格（共 6 格）
    span: i32,
}

const fn sec(text: &'static str) -> W {
    W { role: Role::Sec, cmd: 0, cmd2: 0, text, span: UNITS }
}

const fn chk(cmd: u32, text: &'static str, span: i32) -> W {
    W { role: Role::Check, cmd, cmd2: 0, text, span }
}

const fn rad(cmd: u32, text: &'static str, span: i32) -> W {
    W { role: Role::Radio, cmd, cmd2: 0, text, span }
}

const fn num(down: u32, up: u32, text: &'static str, span: i32) -> W {
    W { role: Role::NumDown, cmd: down, cmd2: up, text, span }
}

const fn col(cmd: u32, text: &'static str, span: i32) -> W {
    W { role: Role::ColorNext, cmd, cmd2: 0, text, span }
}

const fn act(cmd: u32, text: &'static str, span: i32) -> W {
    W { role: Role::Menu, cmd, cmd2: 0, text, span }
}

/// 设置区的全部内容。**这就是规格**：`slots()` 从它算出坐标。
///
/// 顺序 = 屏幕上的顺序（从左到右、从上到下，遇 `sec` 换行）。
/// 一行放满 6 格就自动折行，所以增减控件不用手动改任何坐标。
fn table(page: Page) -> Vec<W> {
    use Role::*;
    match page {
        Page::Widget => vec![
            // ---- 显示内容
            sec("显示内容"),
            chk(MI_CLOCK, "时钟", 2),
            chk(MI_DATE, "日期", 2),
            chk(MI_SECONDS, "秒", 2),
            chk(MI_QUOTE, "格言", 2),
            // 桌面适配一键切换。**放这里而不是「外观」组**：外观组每行都占满
            // 6 格，加控件必然多一行（+28px），而面板高度只剩 39px 的边框余量，
            // 768 屏会静默截断最后一行。这一行只用了 2 格，正好放得下。
            act(MI_DESK_FIT, "桌面适配", 2),
            // ---- 窗口与行为
            sec("窗口与行为"),
            // 三态：始终 / 仅桌面 / 关闭。三个单选正好一行（2+2+2），
            // 换掉原来的单个复选框不会增加面板高度。
            rad(MI_TOPMOST_ALWAYS, "始终置顶", 2),
            rad(MI_TOPMOST_DESKTOP, "仅桌面", 2),
            rad(MI_TOPMOST_OFF, "关闭置顶", 2),
            chk(MI_AUTOHIDE, "全屏时隐藏", 2),
            chk(MI_AUTOSTART, "开机自启", 2),
            chk(MI_LAYOUT, "布局模式（可拖动 / 缩放）", 3),
            chk(MI_PAUSE, "暂停轮播", 2),
            chk(MI_FAV_ONLY, "仅播放收藏夹", 3),
            chk(MI_SHRINK_FIT, "放不下时缩小字号", 3),
            // ---- 版式
            sec("版式"),
            rad(MI_ORIENT_BASE, "横版", 2),
            rad(MI_ORIENT_BASE + 1, "竖版（卷轴）", 3),
            // 竖版形态：三套共用同一块画布，只换页头与对齐。横版下不起作用，
            // 但**不置灰** —— 用户常常先选形态、再切竖版。
            rad(MI_VSTYLE_BASE, "竖排·条幅", 2),
            rad(MI_VSTYLE_BASE + 1, "竖排·极简", 2),
            rad(MI_VSTYLE_BASE + 2, "竖排·栏头", 2),
            // ---- 动效
            sec("动效"),
            // 跑马灯占 3 格（比另外两个宽）：竖版下它的文字会变成
            // 「跑马灯（竖版不支持）」—— 9 个字，2 格（140px）装不下，会顶到隔壁
            // 「静态」的头上。给宽一点比缩成黑话强。
            rad(MI_ANIM_BASE, "跑马灯", 3),
            rad(MI_ANIM_BASE + 1, "静态", 1),
            rad(MI_ANIM_BASE + 2, "淡入淡出", 2),
            rad(MI_ANIM_BASE + 3, "呼吸", 2),
            num(MI_SPEED_DOWN, MI_SPEED_UP, "速度", 4),
            // ---- 外观
            sec("外观"),
            // 渲染模式与阴影是外观属性，不是行为 —— 与版式/动效/颜色同一组。
            // 三个控件正好一行（2+2+2），不增加面板高度预算。
            rad(MI_GLASS, "毛玻璃", 2),
            rad(MI_TEXT, "纯文字", 2),
            chk(MI_SHADOW, "文字阴影", 2),
            num(MI_SCALE_DOWN, MI_SCALE_UP, "整体字号", 3),
            num(MI_OP_DOWN, MI_OP_UP, "不透明度", 3),
            num(MI_CLOCK_DOWN, MI_CLOCK_UP, "时钟字号", 3),
            num(MI_QUOTE_DOWN, MI_QUOTE_UP, "格言字号", 3),
            col(MI_COLOR, "文字颜色", 3),
            col(MI_DATE_COLOR, "日期颜色", 3),
            col(MI_QUOTE_COLOR, "格言颜色", 3),
            num(MI_SPACING_DOWN, MI_SPACING_UP, "格言字距", 3),
            // ---- 操作
            sec("操作"),
            act(MI_PREV, "上一条", 2),
            act(MI_NEXT, "下一条", 2),
            act(MI_FAV, "收藏当前句", 2),
            act(MI_CLOCK_RESET, "时钟归位", 2),
            act(MI_RELOAD, "重载配置 / 格言", 2),
            act(MI_RESET, "回到右上角", 2),
            act(MI_TOGGLE, "隐藏 / 显示挂件", 3),
            W { role: Close, cmd: 0, cmd2: 0, text: "关闭", span: 3 },
        ],
        Page::Island => vec![
            sec("灵动岛（与格言并列的独立功能）"),
            chk(MI_ISLAND, "启用灵动岛", 2),
            chk(MI_ISLAND_UNREAD, "统计未读", 2),
            // 归档开关：关掉之后读过的 `.msg` 直接删，未读退回「本次运行累计」
            chk(MI_ISLAND_KEEP, "保留归档（7 天）", 2),
            // ---- 显示内容：七个片段各占 1 格，一行放 6 个
            //（顺序即显示顺序，最后一项 media 是 `ALL_ITEMS` 的尾部）
            sec("收起态显示内容（勾选顺序即显示顺序）"),
            chk(MI_ISLAND_ITEM_BASE, "时钟", 1),
            chk(MI_ISLAND_ITEM_BASE + 1, "圆点", 1),
            chk(MI_ISLAND_ITEM_BASE + 2, "CPU", 1),
            chk(MI_ISLAND_ITEM_BASE + 3, "内存", 1),
            chk(MI_ISLAND_ITEM_BASE + 4, "电池", 1),
            chk(MI_ISLAND_ITEM_BASE + 5, "消息", 1),
            chk(MI_ISLAND_ITEM_BASE + 6, "媒体", 1),
            // 轮播：0 = 不轮播（此时只有装得下的前几项可见）
            num(MI_ISLAND_ROT_DOWN, MI_ISLAND_ROT_UP, "轮播间隔", 3),
            // ---- 外观：透明度与三种颜色放同一组
            // 「底不透明度」而不是「透明度」：数值越大越实，与配置文件里的
            // `island_body_alpha` 同向，改 ini 的人不会把方向搞反。文字不在
            // 这条通道里（逐像素 alpha 独立），所以调低只影响胶囊底。
            sec("外观（只压胶囊底，文字始终清晰）"),
            // 标签必须 ≤4 字：数值行的标签区是定宽（`num` 的 `− 值 +` 三段
            // 也要地方），5 个字会被 GDI 直接裁掉尾巴 —— 实测「底不透明度」
            // 画出来只剩「底不透明」。分组标题已经交代了「胶囊底」，这里
            // 用 4 字就够。
            num(MI_ISLAND_OP_DOWN, MI_ISLAND_OP_UP, "不透明度", 3),
            col(MI_ISLAND_BODY_COLOR, "胶囊底色", 3),
            col(MI_ISLAND_ACCENT_COLOR, "强调色", 3),
            col(MI_ISLAND_DOT_COLOR, "提示点色", 3),
            // ---- 几何与行为
            sec("几何与行为"),
            num(MI_ISLAND_W_DOWN, MI_ISLAND_W_UP, "展开宽", 3),
            num(MI_ISLAND_H_DOWN, MI_ISLAND_H_UP, "展开高", 3),
            // 新消息的两件事：拉长多久（时长）与提示点用什么颜色。
            num(MI_ISLAND_PEEK_DOWN, MI_ISLAND_PEEK_UP, "拉长时长", 3),
        ],
    }
}

/// 面板上「点一下会发命令」的全部命令码，按屏幕顺序。
///
/// 数值行会贡献**两条**（`−` 和 `+` 是两个独立控件），所以这里推的是 `cmd` + `cmd2`。
/// 自检拿它和期望清单对数：**新加一个控件忘了写断言**，这里就会多出一个没人管的
/// 命令码，`--selftest` 立刻红。
pub fn table_cmds() -> Vec<u32> {
    let mut out = Vec::new();
    for w in Page::ALL.iter().flat_map(|p| table(*p)) {
        if !w.role.interactive() {
            continue;
        }
        out.push(w.cmd);
        if w.cmd2 != 0 {
            out.push(w.cmd2);
        }
    }
    out
}

/// 一个格子（可能是一个控件、一块画出来的内容、或者一段静态文字）。
#[derive(Clone, Copy)]
struct Slot {
    role: Role,
    cmd: u32,
    cmd2: u32,
    text: &'static str,
    rc: RECT,
}

/// 一个已经建出来的控件。`hwnd` 为空表示这一格是自己画的（分组标题 / 色块）。
#[derive(Clone, Copy)]
struct Ctl {
    id: i32,
    hwnd: HWND,
    role: Role,
    cmd: u32,
    cmd2: u32,
    text: &'static str,
    rc: RECT,
    /// 属于哪一页。两页的控件**都建出来**，靠显隐切换 —— 不是销毁重建：
    /// 重建会让 `ID_SETTINGS_BASE + i` 的 id 与 `ctls` 下标关系在两步之间
    /// 不一致，而自检正是拿 id 去点的。
    page: Page,
}

/// 设置面板的全部状态。挂在 `App` 上（和 `Fonts` / `Frame` 一样），
/// 于是窗口过程里 `app()` 一次就够，不必再引一层全局。
pub struct ConfigUi {
    hwnd: HWND,
    list: HWND,
    btn_font_default: HWND,
    /// 「字体：仅列含中文的字体，共 N 个」—— 数量要等枚举完才填，所以留个句柄
    lbl_font_title: HWND,
    /// 「预览：」标签。它也必须留句柄：DPI 变了要重发 `WM_SETFONT`，
    /// 拿不到句柄的那一个会一直用旧字号的字体（看起来像「就它没放大」）。
    lbl_preview: HWND,
    /// 设置区的控件，按 `slots()` 的顺序（与 `table()` 一一对应）
    ctls: Vec<Ctl>,
    /// 列表里的字体名（去重 + 排序 + 只含中文字体）。行序即插入序。
    items: Vec<String>,
    /// 与 `items` 对齐：每行**用它自己的字体**渲染。窗口销毁时逐个 `DeleteObject`。
    item_fonts: Vec<HFONT>,
    /// 控件共用的界面字体
    ui_font: HFONT,
    /// 分组标题用的粗体（就是界面字体的粗一号）
    bold_font: HFONT,
    /// 预览区字体（当前选中字体的放大版）
    preview_font: HFONT,
    /// 选中行底色刷 / 常态底色刷 / 色块描边刷（都是系统色，跟随主题）
    sel_brush: HBRUSH,
    bg_brush: HBRUSH,
    frame_brush: HBRUSH,
    /// **必须等窗口销毁之后才能删**的 GDI 对象。
    ///
    /// 两个来源：
    /// 1. `WM_CTLCOLOR*` 把刷子交给系统后，系统会把它选进控件的 DC；此时
    ///    `DeleteObject` 一律失败（`ERROR_INVALID_HANDLE`），每开关一次漏 3 个。
    /// 2. `WM_SETICON` 设进去的图标，窗口销毁时**不会**替我们释放（文档明确
    ///    由调用方负责），而图标里的位图/掩码是 GDI 对象。
    ///
    /// 所以顺序只能是：`DestroyWindow`（DC 与窗口引用随之消失）→ 再删。
    pending: Vec<HGDIOBJ>,
    /// 本窗口 `WM_SETICON` 设进去的图标。窗口销毁**不会**替我们释放它们
    /// （文档明确由调用方负责），而每个 `LoadImageW` 都是一份新的位图副本。
    /// 关闭时逐个 `DestroyIcon`，否则每开关一次面板漏两个图标。
    icons: Vec<HICON>,
    /// 预览区矩形（客户端坐标）。布局时算出来，绘制时直接用 ——
    /// 两处各算一遍迟早会走偏。
    preview_rc: RECT,
    /// 面板当前所在屏的 DPI **百分比**（96 dpi = 100）。所有布局常量按 96 基准写，
    /// `sp()` 是唯一的换算出口。
    dpi: u32,
    /// 当前显示的是哪一页
    page: Page,
    /// 设置区垂直滚动偏移（物理像素，0 = 顶部）。左列字体列表有自己的滚动条，
    /// 这里只滚右侧的设置表格。
    scroll: i32,
    /// 当前页设置内容的总高度（物理像素，含底部留白）。`clamp_scroll` 用它，
    /// 滚轮 / 滚动条都从这一个数出发。
    content_h: i32,
    /// 左列那个「切到另一页」的按钮
    btn_page: HWND,
}

impl Default for ConfigUi {
    fn default() -> Self {
        ConfigUi {
            hwnd: null_mut(),
            list: null_mut(),
            btn_font_default: null_mut(),
            lbl_font_title: null_mut(),
            lbl_preview: null_mut(),
            ctls: Vec::new(),
            items: Vec::new(),
            item_fonts: Vec::new(),
            ui_font: null_mut(),
            bold_font: null_mut(),
            preview_font: null_mut(),
            sel_brush: null_mut(),
            bg_brush: null_mut(),
            frame_brush: null_mut(),
            pending: Vec::new(),
            icons: Vec::new(),
            preview_rc: unsafe { zeroed() },
            dpi: 100,
            page: Page::Widget,
            scroll: 0,
            content_h: 0,
            btn_page: null_mut(),
        }
    }
}

impl ConfigUi {
    /// 面板是否**真的**还开着。
    ///
    /// 不能只看句柄非空：句柄是个裸 `isize`，窗口被销毁之后它照样非零
    /// （窗口句柄会被复用，别的地方也可能拿着它）。于是「已打开」判断一旦
    /// 依赖它，`open()` 就会走「只 ShowWindow 一个死句柄」的分支 —— 静默无事发生。
    /// `IsWindow` 才是唯一可靠的口径。
    pub fn is_open(&self) -> bool {
        !self.hwnd.is_null() && unsafe { IsWindow(self.hwnd) != 0 }
    }

    /// 面板窗口句柄。给 `--cfgshot` 抓图用（`open` 之后才有值）。
    ///
    /// 只暴露句柄、不暴露整张 `ConfigUi`：抓图是**只读**动作，
    /// 拿得到 HWND 就够 `PrintWindow` 了，不需要改动任何控件状态。
    pub fn hwnd_handle(&self) -> HWND {
        self.hwnd
    }

    /// 列表里的字体项数。给 `--probe` 证明「窗口真的建起来了、列表真的填进去了」用
    /// —— 光看「open() 被调用了」证明不了控件建对没有。
    pub fn list_len(&self) -> usize {
        self.items.len()
    }

    /// 按 id 找回一个控件（`WM_COMMAND` 只给 id，不给指针）
    fn by_id(&self, id: i32) -> Option<&Ctl> {
        self.ctls.iter().find(|c| c.id == id)
    }

    /// 当前缩放倍率（96 dpi 基准 = 1.0）。
    ///
    /// 夹在 48%~480%：`WM_DPICHANGED` 的 `wParam` 是系统给的值，正常情况下
    /// 落在 96~480 之间，但**不能假设**（远程桌面 / 虚拟机里见过 0）。
    /// 倍率一旦是 0，所有尺寸都变 0，控件会集体消失 —— 那不是「显示不对」，
    /// 是「窗口一片空白且无从下手」。夹取是这里唯一的防线。
    fn scale(&self) -> f32 {
        (self.dpi.clamp(48, 480) as f32) / 100.0
    }

    /// 逻辑像素 → 物理像素。**所有**布局常量与自建字号都从这里过一遍。
    fn sp(&self, v: i32) -> i32 {
        (v as f32 * self.scale()).round() as i32
    }

    /// 释放所有 GDI 资源。**新增句柄必须加进来** —— 漏一个就是一次真实泄漏，
    /// 而 `--memtest` 只会报「GDI 对象数在涨」，不会告诉你是谁。
    ///
    /// 刷子**不在这里删**：`WM_CTLCOLOR*` 交给系统后会被选进控件 DC，窗口还活着时
    /// `DeleteObject` 一律失败。它们被挪进 `pending`，等 `DestroyWindow` 之后由
    /// `release_owned_after_destroy` 收尾。
    fn free_resources(&mut self) {
        unsafe {
            for h in self.item_fonts.drain(..) {
                if !h.is_null() {
                    DeleteObject(h as HGDIOBJ);
                }
            }
            for h in [self.ui_font, self.bold_font, self.preview_font] {
                if !h.is_null() {
                    DeleteObject(h as HGDIOBJ);
                }
            }
            for b in [self.sel_brush, self.bg_brush, self.frame_brush] {
                if !b.is_null() {
                    // 推迟到窗口销毁之后：此刻它可能正被某个控件 DC 选中
                    self.pending.push(b as HGDIOBJ);
                }
            }
        }
        self.ui_font = null_mut();
        self.bold_font = null_mut();
        self.preview_font = null_mut();
        self.sel_brush = null_mut();
        self.bg_brush = null_mut();
        self.frame_brush = null_mut();
        self.hwnd = null_mut();
        self.btn_page = null_mut();
        self.list = null_mut();
        self.btn_font_default = null_mut();
        self.lbl_font_title = null_mut();
        self.lbl_preview = null_mut();
        self.ctls.clear();
        self.items.clear();
    }

    /// `DestroyWindow` 之后调用：控件 DC 已随窗口释放、系统也不再持有这些刷子，
    /// 这时 `DeleteObject` 才会成功。放在销毁之前删会**静默失败**
    /// （`ERROR_INVALID_HANDLE`），每开关一次面板就漏 3 个 GDI 句柄。
    fn release_owned_after_destroy(&mut self) {
        unsafe {
            for h in self.pending.drain(..) {
                DeleteObject(h);
            }
            for ic in self.icons.drain(..) {
                if !ic.is_null() {
                    DestroyIcon(ic);
                }
            }
        }
    }

    fn rebuild_preview_font(&mut self, face: &str) {
        unsafe {
            if !self.preview_font.is_null() {
                DeleteObject(self.preview_font as HGDIOBJ);
            }
        }
        self.preview_font = gfx::make_font(self.sp(PREVIEW_PX), FW_NORMAL, &wide(face));
    }

    /// 按**当前 DPI** 重建所有自建字体：界面 / 粗体 / 列表每行 / 预览。
    ///
    /// 只有 `WM_DPICHANGED` 会用到 —— 平时字号只随字体选择变（`rebuild_preview_font`）。
    /// 重建之后**必须**再走一次 `retag_fonts`：子控件的字体是 `WM_SETFONT` 设进去的
    /// 一次性值，不会自己跟着句柄走；旧句柄这时已经 `DeleteObject` 了，
    /// 控件还拿着它就是一个悬垂 GDI 对象，画出来是随机的。
    fn rebuild_scaled_fonts(&mut self, face: &str) {
        unsafe {
            for h in [self.ui_font, self.bold_font, self.preview_font] {
                if !h.is_null() {
                    DeleteObject(h as HGDIOBJ);
                }
            }
            for h in self.item_fonts.drain(..) {
                if !h.is_null() {
                    DeleteObject(h as HGDIOBJ);
                }
            }
        }
        let ui_px = self.sp(UI_FONT_PX);
        let item_px = self.sp(ITEM_PX);
        let yahei = wide("Microsoft YaHei UI");
        self.ui_font = gfx::make_font(ui_px, FW_NORMAL, &yahei);
        self.bold_font = gfx::make_font(ui_px, FW_BOLD, &yahei);
        self.preview_font = gfx::make_font(self.sp(PREVIEW_PX), FW_NORMAL, &wide(face));
        self.item_fonts = self
            .items
            .iter()
            .map(|f| gfx::make_font(item_px, FW_NORMAL, &wide(f)))
            .collect();
    }

    /// 把当前界面字体重新发给每个子控件（DPI 变了才需要）。
    ///
    /// 列表的行高也在这里一起换挡：`LB_SETITEMHEIGHT` 是**物理像素**，
    /// 不跟着放大就会出现「字号 30px、行高 26px」——每行字都压住下一行。
    unsafe fn retag_fonts(&self) {
        let ui = self.ui_font;
        for h in [self.lbl_font_title, self.lbl_preview, self.list, self.btn_font_default] {
            if !h.is_null() {
                SendMessageW(h, WM_SETFONT, ui as WPARAM, 1);
            }
        }
        for c in &self.ctls {
            if !c.hwnd.is_null() {
                SendMessageW(c.hwnd, WM_SETFONT, ui as WPARAM, 1);
            }
        }
        if !self.list.is_null() {
            SendMessageW(self.list, LB_SETITEMHEIGHT, 0, self.sp(ITEM_H) as LPARAM);
        }
    }

    /// 列表里某一行的字体。下标越界时回 null（绘制里再退到界面字体）。
    fn item_font(&self, i: usize) -> HFONT {
        self.item_fonts.get(i).copied().unwrap_or(null_mut())
    }
}

// ---------------------------------------------------------------- 字体枚举

/// 枚举系统里的字体家族名：去重 + 排序 + 去掉 `@` 竖排别名，**不做**中文过滤。
///
/// 拆出来是为了让自检能分别看到「枚举到多少个」和「过滤后剩多少个」——
/// 两个数一对比就知道过滤是不是真的在干活（见 `--selftest` 的字体列表断言）。
pub fn enumerate_font_families() -> Vec<String> {
    let mut sink: Vec<String> = Vec::new();
    unsafe {
        let dc = GetDC(null_mut());
        if dc.is_null() {
            return sink;
        }
        let mut lf: LOGFONTW = zeroed();
        // DEFAULT_CHARSET + 空字体名 = 「把所有字符集的字体家族都列一遍」
        lf.lfCharSet = DEFAULT_CHARSET as u8;
        EnumFontFamiliesExW(dc, &lf, Some(enum_proc), &mut sink as *mut _ as LPARAM, 0);
        ReleaseDC(null_mut(), dc);
    }
    // 同一家族的字重 / 斜体各回调一次，按名字去重（不区分大小写）
    sink.sort_by_key(|a| a.to_lowercase());
    sink.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    sink
}

/// 枚举系统里**能显示中文**的字体家族名。
///
/// 用 `EnumFontFamiliesExW` 而不是读注册表：后者只能拿到「装了哪些名字」，
/// 拿不到「这个字体有没有这个字形」—— 而后者才是这里真正要问的问题。
pub fn enumerate_cjk_fonts() -> Vec<String> {
    let mut names = enumerate_font_families();
    names.retain(|f| font_has_cjk(f));
    names
}

/// `EnumFontFamiliesExW` 的回调。`lparam` 是调用方给的 `&mut Vec<String>`。
unsafe extern "system" fn enum_proc(
    lf: *const LOGFONTW,
    _tm: *const TEXTMETRICW,
    _font_type: u32,
    lparam: LPARAM,
) -> i32 {
    if lf.is_null() {
        return 1;
    }
    let out = &mut *(lparam as *mut Vec<String>);
    let name = &(*lf).lfFaceName;
    // '@' 开头的是「竖排专用」别名条目（@宋体、@微软雅黑…）。它们只是同一套字形的
    // 旋转包装，普通横排选择里列出来纯属噪声 —— 竖版形态自有排版层处理。
    if name[0] == b'@' as u16 {
        return 1;
    }
    let len = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    if len > 0 {
        out.push(String::from_utf16_lossy(&name[..len]));
    }
    1 // 继续枚举
}

/// 这个字体家族有没有 `CJK_SAMPLE` 里每个字的字形。
///
/// 判据是 `GetGlyphIndicesW`：它把字符映射成字形索引，配上
/// `GGI_MARK_NONEXISTING_GLYPHS` 时「没有的字形」回 `0xFFFF`（而不是静默回 0），
/// 于是「有没有」变成一次可判定的比较。
///
/// 注意这里创建字体时**必须**指名 face：`CreateFontW` 拿到一个不存在的名字
/// 会静默退回默认字体，那会让「有没有字形」这个问题的答案变成「问的是另一个字体」。
pub fn font_has_cjk(face: &str) -> bool {
    unsafe {
        let hf = gfx::make_font(24, FW_NORMAL, &wide(face));
        if hf.is_null() {
            return false;
        }
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            DeleteObject(hf as HGDIOBJ);
            return false;
        }
        let old = SelectObject(dc, hf as HGDIOBJ);
        let chars: Vec<u16> = CJK_SAMPLE.encode_utf16().collect();
        let mut gi = [0u16; 16];
        let n = GetGlyphIndicesW(
            dc,
            chars.as_ptr(),
            chars.len() as i32,
            gi.as_mut_ptr(),
            GGI_MARK_NONEXISTING_GLYPHS,
        );
        let ok = n as usize == chars.len() && gi[..chars.len()].iter().all(|&g| g != 0xFFFF);
        SelectObject(dc, old);
        DeleteDC(dc);
        DeleteObject(hf as HGDIOBJ);
        ok
    }
}

// ---------------------------------------------------------------- 读当前值：只读、只认命令码
//
// 下面三个函数是「一条命令码 → 当前该显示成什么」的唯一出口。它们和 `on_menu` 的
// 写入口共用同一批 `MI_*` 常量，所以「读的」和「写的」不可能指向不同的字段。

/// 复选框的状态。`MI_AUTOSTART` 特殊：它不在 `cfg` 里，注册表才是唯一状态源。
fn read_bool(a: &App, cmd: u32) -> bool {
    let c = a.cfg();
    match cmd {
        MI_CLOCK => c.show_clock,
        MI_DATE => c.show_date,
        MI_QUOTE => c.show_quote,
        MI_SECONDS => c.seconds,
        MI_SHADOW => c.shadow,
        MI_AUTOHIDE => c.auto_hide_fs,
        MI_LAYOUT => c.layout_mode,
        MI_PAUSE => c.paused,
        MI_FAV_ONLY => c.fav_only,
        MI_SHRINK_FIT => c.shrink_fit,
        MI_AUTOSTART => crate::autostart::enabled(),
        // 岛的三个开关：**必须在这里出现**。少了它们的症状是「勾了又弹回未勾」，
        // 因为 `on_setting_click` 会按 `read_bool` 的结果判断「要不要发命令」，
        // 读回来的永远是 `false` ⇒ 每点一次都发命令、每画一次都显示未勾。
        MI_ISLAND => c.island,
        MI_ISLAND_UNREAD => c.island_unread,
        MI_ISLAND_KEEP => c.island_events_keep,
        _ if (MI_ISLAND_ITEM_BASE..MI_ISLAND_ITEM_BASE + 7).contains(&cmd) => {
            let item = crate::island::content::ALL_ITEMS[(cmd - MI_ISLAND_ITEM_BASE) as usize].1;
            crate::island::content::Items::parse(&c.island_items)
                .order
                .contains(&item)
        }
        _ => false,
    }
}

/// 单选项是否被选中。
fn read_radio(a: &App, cmd: u32) -> bool {
    let c = a.cfg();
    if cmd == MI_GLASS {
        return c.mode == Mode::Glass;
    }
    if cmd == MI_TEXT {
        return c.mode == Mode::TextOnly;
    }
    if cmd == MI_TOPMOST_ALWAYS {
        return c.topmost == TopmostMode::Always;
    }
    if cmd == MI_TOPMOST_DESKTOP {
        return c.topmost == TopmostMode::DesktopOnly;
    }
    if cmd == MI_TOPMOST_OFF {
        return c.topmost == TopmostMode::Off;
    }
    if (MI_ORIENT_BASE..MI_ORIENT_BASE + 2).contains(&cmd) {
        return c.orient == Orient::all()[(cmd - MI_ORIENT_BASE) as usize];
    }
    if (MI_VSTYLE_BASE..MI_VSTYLE_BASE + 3).contains(&cmd) {
        return c.v_style == VStyle::all()[(cmd - MI_VSTYLE_BASE) as usize];
    }
    if (MI_ANIM_BASE..MI_ANIM_BASE + 4).contains(&cmd) {
        return c.anim == Anim::all()[(cmd - MI_ANIM_BASE) as usize];
    }
    false
}

/// 数值行要显示的文字。同一行的两条命令（−/+）显示同一个值。
fn num_text(a: &App, cmd: u32) -> String {
    let c = a.cfg();
    match cmd {
        MI_OP_DOWN | MI_OP_UP => format!("{}%", c.opacity * 100 / 255),
        MI_SPEED_DOWN | MI_SPEED_UP => c.speed.to_string(),
        MI_SCALE_DOWN | MI_SCALE_UP => format!("{}%", c.scale),
        MI_CLOCK_DOWN | MI_CLOCK_UP => format!("{}%", c.clock_scale),
        MI_QUOTE_DOWN | MI_QUOTE_UP => format!("{}%", c.quote_scale),
        MI_SPACING_DOWN | MI_SPACING_UP => c.letter_spacing.to_string(),
        // 轮播 0 写「关」而不是「0s」：这一行最容易让人以为「0 秒切一次」
        MI_ISLAND_ROT_DOWN | MI_ISLAND_ROT_UP => {
            if c.island_rotate <= 0 {
                "关".to_string()
            } else {
                format!("{}s", c.island_rotate)
            }
        }
        // 与挂件「不透明度」同一量纲（百分比）。ini 里仍存 0..255 裸值，
        // 只有显示层换算 —— 同一面板两种量纲会让用户无法对照。
        MI_ISLAND_OP_DOWN | MI_ISLAND_OP_UP => {
            format!("{}%", c.island_body_alpha * 100 / 255)
        }
        MI_ISLAND_W_DOWN | MI_ISLAND_W_UP => format!("{}px", c.island_w),
        MI_ISLAND_H_DOWN | MI_ISLAND_H_UP => format!("{}px", c.island_h),
        MI_ISLAND_PEEK_DOWN | MI_ISLAND_PEEK_UP => {
            if c.island_peek_ms <= 0 {
                "关".to_string()
            } else {
                format!("{}s", c.island_peek_ms / 1000)
            }
        }
        _ => String::new(),
    }
}

/// 颜色行要显示的东西：`(色块用的 0x00RRGGBB, 名字)`。
/// 格言色可能是 `COLOR_UNSET`（= 跟随主色），色块得拿**生效值**画，
/// 名字得是「跟随主色」而不是一个十六进制 —— 显示的和实际画出来的必须是一回事。
fn color_info(a: &App, cmd: u32) -> (u32, String) {
    let c = a.cfg();
    match cmd {
        MI_COLOR => (c.color, fmt_color(c.color)),
        MI_DATE_COLOR => (c.date_color, fmt_color(c.date_color)),
        MI_QUOTE_COLOR => (c.quote_paint_color(), config::quote_color_label(c.quote_color)),
        MI_ISLAND_BODY_COLOR => (c.island_body_color, fmt_color(c.island_body_color)),
        MI_ISLAND_ACCENT_COLOR => (c.island_accent_color, fmt_color(c.island_accent_color)),
        MI_ISLAND_DOT_COLOR => (c.island_dot_color, fmt_color(c.island_dot_color)),
        _ => (0, String::new()),
    }
}

/// 竖版下「跑马灯」是无效的（`eff_anim` 会把它降级成静态）。
/// 菜单里那条是置灰 + 写明原因，面板里也要给出同一个信号 —— 否则用户点了
/// 跑马灯看它不动，只会以为坏了。
fn anim_label(anim: Anim, vertical: bool) -> String {
    match (anim, vertical) {
        (Anim::Marquee, true) => "跑马灯（竖版不支持）".to_string(),
        _ => anim.label().to_string(),
    }
}

/// 固定角色（不随 `cfg` 变）的期望文字；动态显示的返回 `None`。
fn ctl_expected_text(a: &App, c: &Ctl) -> Option<String> {
    match c.role {
        Role::NumVal => Some(num_text(a, c.cmd)),
        Role::ColorName => Some(color_info(a, c.cmd).1),
        Role::Radio if (MI_ANIM_BASE..MI_ANIM_BASE + 4).contains(&c.cmd) => {
            let anim = Anim::all()[(c.cmd - MI_ANIM_BASE) as usize];
            Some(anim_label(anim, a.cfg().orient == Orient::Vertical))
        }
        // 桌面适配按钮当「读数」用：不打开面板也知道现在是哪一档。
        // 只有这一个 Role::Menu 需要动态文本，其余按钮文案是固定的。
        Role::Menu if c.cmd == MI_DESK_FIT => {
            Some(format!("桌面适配·{}", config::fit_label(a.cfg().fit)))
        }
        _ => None,
    }
}

/// 这个控件此刻该不该是可用的。
fn ctl_enabled(a: &App, c: &Ctl) -> bool {
    // 竖版下跑马灯不可选（点了也不会生效）
    if c.role == Role::Radio && c.cmd == MI_ANIM_BASE && a.cfg().orient == Orient::Vertical {
        return false;
    }
    // 展开高已到内容下限：再减只会裁掉消息行，「−」置灰给出信号
    //（与 on_menu / config 加载的夹取共用 `EXPAND_MIN_H`）。
    if c.role == Role::NumDown
        && c.cmd == MI_ISLAND_H_DOWN
        && a.cfg().island_h <= crate::island::geom::EXPAND_MIN_H
    {
        return false;
    }
    true
}

// ---------------------------------------------------------------- 布局

/// 按表格把每个控件的位置算出来。**纯函数**：同样的客户区尺寸必得同样的结果，
/// 于是「创建」和「重新布局」用同一份坐标，不可能对不上。
///
/// 折行规则就一条：一行 6 格，放不下就换行；遇到分组标题强制换行。
///
/// `_ch` 现在不参与计算：行高是固定的，最小窗口高度（`MIN_TRACK_H`）已经保证
/// 整张表放得下。留这个参数是为了让签名和 `layout_children` 一致，读代码时不必
/// 怀疑「高度是不是在别处被用了」。
fn slots(cw: i32, _ch: i32, k: f32, page: Page) -> Vec<Slot> {
    // 进来先把物理客户区换成**逻辑**尺寸：下面的算式全是 96 dpi 基准的常量。
    let cw = if k > 0.0 {
        (cw as f32 / k).round() as i32
    } else {
        cw
    };
    let rx = PAD + LIST_W + GAP;
    let rw = (cw - rx - PAD).max(UNITS * 40);
    let unit = (rw / UNITS).max(40);
    let mut out: Vec<Slot> = Vec::new();
    let (mut col, mut y) = (0i32, PAD);
    // 当前这一行是不是已经放了东西。分组标题必须**另起一行**，否则它会落在
    // 上一段的最后一行上面（画出来的标题和控件叠在一起 —— 打印一遍坐标才看出来）。
    let mut line_used = false;

    for w in table(page) {
        if w.role == Role::Sec {
            if line_used {
                y += ROW_H;
                col = 0;
                line_used = false;
            }
            out.push(Slot {
                role: Role::Sec,
                cmd: 0,
                cmd2: 0,
                text: w.text,
                rc: RECT { left: rx, top: y, right: rx + rw, bottom: y + SEC_H },
            });
            y += SEC_H + SEC_GAP;
            continue;
        }
        if col + w.span > UNITS {
            y += ROW_H;
            col = 0;
        }
        line_used = true;
        let x0 = rx + col * unit;
        let x1 = rx + (col + w.span) * unit;
        let top = y + CTL_INSET_Y;
        let bottom = y + ROW_H - CTL_INSET_Y;
        let push = |out: &mut Vec<Slot>, role: Role, cmd: u32, cmd2: u32, text: &'static str, l: i32, r: i32| {
            out.push(Slot { role, cmd, cmd2, text, rc: RECT { left: l, top, right: r, bottom } });
        };
        match w.role {
            Role::Check | Role::Radio | Role::Menu | Role::Close => {
                push(&mut out, w.role, w.cmd, w.cmd2, w.text, x0, x1 - 2);
            }
            Role::NumDown => {
                // 标签 | [−] | 值 | [+]
                // 两个按钮**各自**都带着成对的两条命令（自己的 + 反向的），
                // 这样 `inverse_cmd()` 不必去猜「同一行的另一条叫什么」。
                push(&mut out, Role::Label, w.cmd, 0, w.text, x0 + 2, x0 + NUM_LABEL_W);
                let b = x0 + NUM_LABEL_W;
                push(&mut out, Role::NumDown, w.cmd, w.cmd2, "−", b, b + NUM_STEP_W);
                push(
                    &mut out,
                    Role::NumVal,
                    w.cmd,
                    w.cmd2,
                    "",
                    b + NUM_STEP_W,
                    b + NUM_STEP_W + NUM_VAL_W,
                );
                let p = b + NUM_STEP_W + NUM_VAL_W;
                push(&mut out, Role::NumUp, w.cmd2, w.cmd, "+", p, p + NUM_STEP_W);
            }
            Role::ColorNext => {
                // 标签 | 色块 | 名称 | [改]
                push(&mut out, Role::Label, w.cmd, 0, w.text, x0 + 2, x0 + NUM_LABEL_W);
                let s = x0 + NUM_LABEL_W;
                push(
                    &mut out,
                    Role::ColorSwatch,
                    w.cmd,
                    0,
                    "",
                    s + 2,
                    s + 2 + COLOR_SWATCH_W,
                );
                let n = s + 2 + COLOR_SWATCH_W + COLOR_SWATCH_GAP;
                push(&mut out, Role::ColorName, w.cmd, 0, "", n, (x1 - COLOR_BTN_W - 6).max(n + 20));
                push(
                    &mut out,
                    Role::ColorNext,
                    w.cmd,
                    0,
                    "改",
                    x1 - COLOR_BTN_W,
                    x1 - 2,
                );
            }
            _ => {}
        }
        col += w.span;
    }
    // 出去时统一乘回物理像素。**这是唯一的缩放出口** —— 中间那几十处
    // `x0 + NUM_LABEL_W` 之类的加法全在逻辑坐标系里做，于是不管倍率是多少，
    // 「标签 74 逻辑 + 按钮 26 逻辑」都不会互相压住（只缩终点不缩分段的写法
    // 会在 200% 屏上让字挤出自己的格子）。
    if k != 1.0 && k > 0.0 {
        for s in &mut out {
            s.rc = RECT {
                left: (s.rc.left as f32 * k).round() as i32,
                top: (s.rc.top as f32 * k).round() as i32,
                right: (s.rc.right as f32 * k).round() as i32,
                bottom: (s.rc.bottom as f32 * k).round() as i32,
            };
        }
    }
    out
}

/// 左列 + 设置区一起摆。窗口可缩放，所以每一处都从**当前**客户区算，不缓存尺寸。
unsafe fn layout_children(c: &mut ConfigUi, cw: i32, ch: i32) {
    let k = c.scale();
    // ---- 设置区：表格决定，重新算一遍坐标（控件已在 WM_CREATE 建好）
    //
    // 两页的控件都存在于同一个 `ctls` 里，顺序是「先整页 Widget、再整页 Island」。
    // 所以这里**按页取各自的槽位**，页内再按顺序配对 —— 不能用全局下标，
    // 否则第二页的控件会被摆到第一页的坐标上去（隐藏着看不出来，一显形就全乱）。
    //
    // 内容高于客户区时只滚右侧设置区：左列（字体列表 / 预览）有自己的滚动条，
    // 跟着整页滚会让「字体列表」在设置区滚动时跑出屏幕。
    let cur_slots = slots(cw, ch, k, c.page);
    c.content_h = cur_slots.iter().map(|s| s.rc.bottom).max().unwrap_or(0) + c.sp(PAD);
    let max_scroll = (c.content_h - ch).max(0);
    // 窗口变高 / 切页 / DPI 变化后原来的偏移可能已经越界，先夹回来。
    c.scroll = c.scroll.clamp(0, max_scroll);

    for page in Page::ALL {
        let off = if page == c.page { c.scroll } else { 0 };
        let mut it = c.ctls.iter_mut().filter(|x| x.page == page);
        for mut slot in slots(cw, ch, k, page).into_iter() {
            let Some(ctl) = it.next() else { break };
            slot.rc.top -= off;
            slot.rc.bottom -= off;
            ctl.rc = slot.rc;
            if ctl.hwnd.is_null() {
                continue;
            }
            MoveWindow(
                ctl.hwnd,
                slot.rc.left,
                slot.rc.top,
                (slot.rc.right - slot.rc.left).max(8),
                (slot.rc.bottom - slot.rc.top).max(8),
                1,
            );
        }
    }
    update_scrollbar(c, ch);

    // ---- 左列：标题 → 字体列表 → [恢复默认字体] → 预览
    // 全部走 `sp()`：这里是物理像素，不换算的话 150% 屏上列表只有半列宽。
    let preview_bottom = ch - c.sp(PAD);
    let preview_top = preview_bottom - c.sp(PREVIEW_H);
    let lbl_preview_y = preview_top - c.sp(20) - c.sp(4);
    let btn_y = lbl_preview_y - c.sp(8) - c.sp(BTN_H);
    let list_top = c.sp(PAD) + c.sp(20) + c.sp(6);
    let list_h = (btn_y - c.sp(8) - list_top).max(c.sp(80));

    // 两个 `STATIC` 标签也必须在这里摆：它们的初始矩形只是占位，
    // 不跟着走的话「预览：」会一直停在窗口**顶部**（离预览框十万八千里），
    // 而 150% 屏上还会因为矩形没放大被字撑爆、折成两行再被裁掉。
    MoveWindow(c.lbl_font_title, c.sp(PAD), c.sp(PAD), c.sp(LIST_W), c.sp(20), 1);
    MoveWindow(c.lbl_preview, c.sp(PAD), lbl_preview_y, c.sp(LIST_W), c.sp(20), 1);
    MoveWindow(c.list, c.sp(PAD), list_top, c.sp(LIST_W), list_h, 1);
    MoveWindow(c.btn_font_default, c.sp(PAD), btn_y, c.sp(BTN_W_FONT_DEFAULT), c.sp(BTN_H), 1);
    // 切页按钮占左列剩下的宽度：放得下一行中文，也不跟上面那个按钮抢位置
    let page_x = c.sp(PAD + BTN_W_FONT_DEFAULT + 8);
    let page_w = (c.sp(PAD + LIST_W) - page_x).max(c.sp(60));
    MoveWindow(c.btn_page, page_x, btn_y, page_w, c.sp(BTN_H), 1);

    c.preview_rc = RECT {
        left: c.sp(PAD),
        top: preview_top,
        right: c.sp(PAD + LIST_W),
        bottom: preview_bottom,
    };
}

/// 把滚动范围 / 页大小 / 当前位置交给系统滚动条。
///
/// 没有可滚内容时 `nMax == nPage - 1`，Windows 会把滑块画成「满格且不可拖」，
/// 不会出现一个能拖动却什么都不动的假滚动条。
unsafe fn update_scrollbar(c: &ConfigUi, ch: i32) {
    if c.hwnd.is_null() {
        return;
    }
    let mut si: SCROLLINFO = zeroed();
    si.cbSize = size_of::<SCROLLINFO>() as u32;
    // `SIF_DISABLENOSCROLL`：没有可滚内容时**保留滚动条位置**（画成禁用），
    // 而不是让它自动消失。滚动条一显一隐会改变客户区宽度（17px / 26px），
    // 窗口尺寸预算与跨屏 DPI 等比都会跟着抖；常驻反而稳定、也更容易发现。
    si.fMask = SIF_RANGE | SIF_PAGE | SIF_POS | SIF_DISABLENOSCROLL;
    si.nMin = 0;
    si.nMax = c.content_h.max(ch).max(1) - 1;
    si.nPage = ch.max(1) as u32;
    si.nPos = c.scroll;
    SetScrollInfo(c.hwnd, SB_VERT, &si, 1);
}

/// 设置区滚动到 `new_pos`（物理像素）。越界自动夹取；位置没变时不做任何事，
/// 避免滚轮停在边界上还反复重排全部控件。
unsafe fn scroll_settings(c: &mut ConfigUi, ch: i32, new_pos: i32) {
    let max_scroll = (c.content_h - ch).max(0);
    let next = new_pos.clamp(0, max_scroll);
    if next == c.scroll || c.hwnd.is_null() {
        return;
    }
    c.scroll = next;
    let mut cli: RECT = zeroed();
    if GetClientRect(c.hwnd, &mut cli) != 0 {
        layout_children(c, cli.right, cli.bottom);
    }
    InvalidateRect(c.hwnd, null(), 1);
}

// ---------------------------------------------------------------- 打开 / 关闭

/// 百分数 DPI（100 = 96 dpi）→ `adjust_window_rect_for_dpi` 要的原始值。
///
/// 这两个单位在本 crate 里各有一套（`Config::dpi` 存百分数，系统 API 收 96 基准），
/// `ffi::dpi_pct` 是「原始 → 百分数」，这里是反向。125% → 120、150% → 144，
/// 常见档位都是整除，不会因为来回换算出偏差。
fn raw_dpi(pct: u32) -> u32 {
    ((pct as f32) * 0.96).round() as u32
}

/// 容纳 `lw × lh`（**逻辑**客户区）所需的**窗口**尺寸（物理像素）。
///
/// 标题栏和边框必须算进去，且要按**目标屏**的 DPI 算 —— 150% 屏的标题栏
/// 比 96 基准高一半，拿 96 的结果建窗会让客户区整整矮一截（最后一行贴边）。
unsafe fn window_size_for_client(lw: i32, lh: i32, k: f32, dpi_raw: u32) -> (i32, i32) {
    let mut rc = RECT {
        left: 0,
        top: 0,
        right: (lw as f32 * k).round() as i32,
        bottom: (lh as f32 * k).round() as i32,
    };
    if crate::ffi::adjust_window_rect_for_dpi(
        &mut rc,
        WS_OVERLAPPEDWINDOW | WS_VSCROLL,
        WS_EX_APPWINDOW,
        0,
        dpi_raw,
    )
    .is_none()
    {
        AdjustWindowRectEx(
            &mut rc,
            WS_OVERLAPPEDWINDOW | WS_VSCROLL,
            0,
            WS_EX_APPWINDOW,
        );
    }
    // `AdjustWindowRectEx(ForDpi)` **不把 WS_VSCROLL 的宽度算进去**。
    // 不补这 17px（150% 屏约 26px），客户区就会从 800 缩成 783，
    // 「跨屏 DPI 等比」断言会在 150% 上差出 25px —— 那不是缩放错了，
    // 是宽度预算少算了滚动条。
    let sb = ((17.0 * dpi_raw as f32 / 96.0).round() as i32).max(0);
    rc.right += sb;
    (rc.right - rc.left, rc.bottom - rc.top)
}

/// 打开设置面板。已经开着就置前，不重复建。
pub fn open(a: &mut App) {
    trace(
        "cfg",
        &format!(
            "open 进入: hwnd={:?} is_open={} fg={:?}",
            a.config.hwnd,
            a.config.is_open(),
            unsafe { GetForegroundWindow() }
        ),
    );
    if a.config.is_open() {
        bring_to_front(a.config.hwnd);
        trace("cfg", "已开着 → 置前返回");
        return;
    }
    // 句柄非空、窗口却已经不在了（外部销毁 / 会话切换 / 桌面重建）：
    // 不清掉这个槽位，`is_open()` 会一直返回真，于是每次按热键都只是
    // `ShowWindow` 一个死句柄 —— 静默失败，表现为「面板再也打不开」。
    if !a.config.hwnd.is_null() {
        a.config.hwnd = null_mut();
    }

    unsafe {
        let hinst = crate::app::module_handle();
        let cls = wide(CFG_CLASS);
        // 窗口类**只注册一次**。
        //
        // `RegisterClassW` 重入必然失败（类已存在），而 `wc.hIcon` 是
        // `LoadImageW` 每次新建的一份图标 —— 重复走到这里就等于每开一次
        // 设置面板漏掉一个图标（连同它里面的位图）。首次注册失败时把标志退回去，
        // 下次还能再试。
        static CLASS_REG: AtomicBool = AtomicBool::new(false);
        if !CLASS_REG.load(Ordering::Relaxed) {
            let mut wc: WNDCLASSW = zeroed();
            wc.style = CS_HREDRAW | CS_VREDRAW;
            wc.lpfnWndProc = Some(config_proc);
            wc.hInstance = hinst;
            wc.hCursor = LoadCursorW(null_mut(), IDC_ARROW_RES);
            wc.hIcon = crate::icon::app_icon(32, 32);
            // COLOR_WINDOW + 1：让系统按主题给底色（浅色主题白、深色主题深）。
            // 静态文字控件自己的类刷子是 COLOR_BTNFACE，会在白底上留下灰块 ——
            // 那一路由 `WM_CTLCOLORSTATIC` 处理（见 `config_proc`）。
            wc.hbrBackground = (COLOR_WINDOW + 1) as HBRUSH;
            wc.lpszClassName = cls.as_ptr();
            if RegisterClassW(&wc) != 0 {
                CLASS_REG.store(true, Ordering::Relaxed);
            }
        }

        // 窗口尺寸由客户区反推（含标题栏与边框）。
        // 建窗前不知道窗口会落在哪块屏，先按**系统 DPI** 估一版；
        // 建完 `create_children` 会读回**实际所在屏**的 DPI，若不同就在下面重算一次。
        let dpi0 = crate::ffi::dpi_for_system()
            .map(crate::ffi::dpi_pct)
            .unwrap_or(100)
            .clamp(48, 480) as u32;
        let k0 = dpi0 as f32 / 100.0;
        // WS_VSCROLL：右侧设置区的垂直滚动条。放在**顶层窗口**上而不是
        // 自绘一个，是为了直接拿到系统的拖拽 / 翻页 / 键盘行为。
        let style = WS_OVERLAPPEDWINDOW | WS_VSCROLL;
        let (ww, wh) = window_size_for_client(CLIENT_W, CLIENT_H, k0, raw_dpi(dpi0));
        // 高 DPI 屏上 800×664 逻辑尺寸会变成 1600×1328 物理像素，直接超出
        // 1080p 工作区。建窗前先按工作区限高（宽度同理），剩下的内容交给滚动条。
        let wa0 = cursor_work_area();
        let max_h = (wa0.bottom - wa0.top - 32).max(320);
        let max_w = (wa0.right - wa0.left - 16).max(320);
        let (ww, wh) = (ww.min(max_w), wh.min(max_h));
        let (x, y) = place_on_cursor_screen(ww, wh);

        let title = wide("desk-geyan 设置");
        let h = CreateWindowExW(
            // WS_EX_APPWINDOW：设置面板是普通的可交互窗口，该出现在任务栏里
            WS_EX_APPWINDOW,
            cls.as_ptr(),
            title.as_ptr(),
            style,
            x,
            y,
            ww,
            wh,
            null_mut(),
            null_mut(),
            hinst,
            null(),
        );
        if h.is_null() {
            trace("cfg", "CreateWindowExW 失败");
            return;
        }
        // CreateWindowExW 的嵌套 WM_CREATE 在 `with_app` 闸门下会被交回
        // DefWindowProc；因此子控件事后显式建一次。
        create_children(a, h);
        // 尺寸校正：估的那一版如果和实际所在屏不一致，按真实 DPI 重算并重新摆位。
        // 这一步不能省 —— 系统只在**窗口跨越 DPI 边界**时发 `WM_DPICHANGED`，
        // 「新建时就在 150% 屏上」不会触发它（窗口一开始就在那儿，没跨过任何边界）。
        let k = a.config.scale();
        if (k - k0).abs() > f32::EPSILON {
            let (ww, wh) = window_size_for_client(CLIENT_W, CLIENT_H, k, raw_dpi(a.config.dpi));
            let wa = cursor_work_area();
            let max_h = (wa.bottom - wa.top - 32).max(320);
            let max_w = (wa.right - wa.left - 16).max(320);
            let (ww, wh) = (ww.min(max_w), wh.min(max_h));
            let (x, y) = place_on_cursor_screen(ww, wh);
            SetWindowPos(h, null_mut(), x, y, ww, wh, SWP_NOZORDER | SWP_NOACTIVATE);
            // 同上：`SetWindowPos` 带出的 WM_SIZE 也被闸门挡掉了，得显式重排一次。
            let mut cli: RECT = zeroed();
            if GetClientRect(h, &mut cli) != 0 {
                layout_children(&mut a.config, cli.right, cli.bottom);
            }
        }
        let (icon_small, icon_big) = crate::icon::window_icons();
        a.config.icons.push(icon_small);
        a.config.icons.push(icon_big);
        SendMessageW(h, WM_SETICON, 0, icon_small as LPARAM); // ICON_SMALL
        SendMessageW(h, WM_SETICON, 1, icon_big as LPARAM); // ICON_BIG
        bring_to_front(h);
        // 焦点给面板本身而不是字体列表：这样滚轮先到父窗口，由它按光标
        // 位置决定「滚列表还是滚设置区」。列表拿到焦点时，光标停在设置区
        // 上滚轮也会去翻字体，用户会觉得「滚错了地方」。
        SetFocus(h);
        trace(
            "cfg",
            &format!(
                "open 完成: hwnd={:?} 可见={} 成为前台={}",
                h,
                IsWindowVisible(h),
                GetForegroundWindow() == h
            ),
        );
    }
}

/// 把设置面板拉到最前（新建后 / 已存在时都走这里）。
///
/// **只调 `SetForegroundWindow` 是不够的。** 进程不是前台进程时，这个调用会被
/// 系统**静默拒绝** —— 没有返回值可查、没有异常，只是面板留在别的窗口下面。
/// 用户的体感是「按了 Ctrl+Alt+O，面板没出来」，而面板其实好好开着，
/// 于是他再按几次、再关一次，结论就成了「面板坏了、唤不出来」。
///
/// 手法是先 `SetWindowPos` 到 TOPMOST 再立刻落回 NOTOPMOST：系统把这次位置
/// 变更认作「用户意图」，随后 `SetForegroundWindow` 才有资格生效。这不是绕
/// 安全策略 —— 面板本来就是用户按热键/菜单叫出来的，本来就该到最前。
///
/// **但这招只在「我们已经是前台进程」时管用。** 从托盘菜单进来的路径恰好不是：
/// 点的是托盘图标，输入事件落在 `explorer` 的窗口上，本进程没拿到「最后输入」
/// 资格；`show_menu` 里那句 `SetForegroundWindow(a.panel)` 本身就会失败
/// （挂件被隐藏时更必然失败，隐藏窗口不能成为前台）。于是面板在 Chrome 后面
/// 建出来、可见、拿不到焦点 —— 全程无返回值可查，症状是「点了没反应」。
///
/// 所以收口分两层：
///
/// 1. **能拿前台就拿**：`SetForegroundWindow` 有资格时是对的，不惊动别人；
/// 2. **拿不到就保证「看得见、点得到」**：把窗口顶到非置顶带的最高层。
///    系统限制的是「激活」，不限制 z 序 —— 所以这一步必定生效，
///    用户看见面板、点它一下自然就激活了。
///
/// 为什么不硬抢激活：`SwitchToThisWindow`（Alt+Tab 的内部实现）和
/// `AttachThreadInput` 都试过实测，在「本进程既不是前台、也没有最后输入」时
/// 一个空转一个直接返回失败 —— 强抢激活在这条路径上本来就无解，
/// 把力气花在「至少看得见」上才是可交付的。
///
/// `SW_RESTORE` 而不是 `SW_SHOWNORMAL`：面板被最小化时前者会还原，
/// 后者在已最小化的情况下不保证展开到可用尺寸。
fn bring_to_front(hwnd: HWND) {
    unsafe {
        ShowWindow(hwnd, SW_RESTORE);
        SetWindowPos(hwnd, HWND_TOPMOST as HWND, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
        SetWindowPos(hwnd, HWND_NOTOPMOST as HWND, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);

        SetForegroundWindow(hwnd);
        // z 序与键盘焦点都要单独收：`SetForegroundWindow` 成功时它们自然到位，
        // 失败时这两个调用至少把窗口顶到最上、让键盘焦点落过来。
        BringWindowToTop(hwnd);
        SetFocus(hwnd);

        let fg_before_switch = GetForegroundWindow();
        if fg_before_switch != hwnd {
            // 拿不到前台资格（本进程不是前台、也没有「最后输入」）：
            // 这时**不要**继续去抢激活，而是保证「看得见、点得到」——
            // 把窗口顶到非置顶带的最高层。系统只限制「激活」，
            // 不限制 z 序，所以这一步必定生效；用户点它一下自然就激活了。
            SetWindowPos(hwnd, HWND_TOP as HWND, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
            trace(
                "raise",
                &format!(
                    "hwnd={hwnd:?} 抢前台失败 fg={fg_before_switch:?} 已顶到 HWND_TOP"
                ),
            );
        }
    }
}

/// 关掉设置面板（退出程序时用；用户点 X 也走同一条路）。
pub fn close(a: &mut App) {
    let hwnd = a.config.hwnd;
    if hwnd.is_null() {
        return;
    }
    // DestroyWindow 的嵌套 WM_DESTROY 同样会被闸门挡掉，所以资源在这里
    // 显式释放；`free_resources` 会先清空句柄，销毁用保存下来的局部值。
    a.config.free_resources();
    // 窗口可能已经不在了（外部销毁）：`DestroyWindow` 对死句柄会失败，
    // 但不该因此把「清资源」也一起跳掉 —— 那会留下一堆悬空的 GDI 句柄。
    unsafe {
        if IsWindow(hwnd) != 0 {
            DestroyWindow(hwnd);
        }
    }
    a.config.release_owned_after_destroy();
}

/// 把窗口摆到「光标所在那块屏」的**底部居中**。
///
/// 为什么要靠下：挂件默认待在右上角，设置面板是要一边改一边看挂件的 ——
/// 摆在正中很容易把挂件整块盖住，那就成了盲改。
fn cursor_work_area() -> RECT {
    unsafe {
        let mut pt: POINT = zeroed();
        GetCursorPos(&mut pt);
        let hmon = MonitorFromPoint(POINT { x: pt.x, y: pt.y }, MONITOR_DEFAULTTONEAREST);
        let mut mi: MONITORINFO = zeroed();
        mi.cbSize = size_of::<MONITORINFO>() as u32;
        if !hmon.is_null() && GetMonitorInfoW(hmon, &mut mi) != 0 {
            mi.rcWork
        } else {
            RECT {
                left: 0,
                top: 0,
                right: GetSystemMetrics(SM_CXSCREEN).max(1024),
                bottom: GetSystemMetrics(SM_CYSCREEN).max(768),
            }
        }
    }
}

fn place_on_cursor_screen(ww: i32, wh: i32) -> (i32, i32) {
    let wa = cursor_work_area();
    {
        // 全部用**绝对屏幕坐标**。旧实现先把 y 算成「相对工作区顶部」，
        // 又加了一次 `wa.top`，顶部任务栏或副屏（top > 0）时面板会向下偏移。
        let x = (wa.left + ((wa.right - wa.left) - ww) / 2)
            .clamp(wa.left, (wa.right - ww).max(wa.left));
        let y = (wa.bottom - wh - 24).max(wa.top);
        (x, y)
    }
}

// ---------------------------------------------------------------- 子控件

/// 建一个子控件：统一在这里设字体，免得漏掉一处。
#[allow(clippy::too_many_arguments)]
unsafe fn make_child(
    parent: HWND,
    class: &str,
    ex_style: u32,
    text: &str,
    style: u32,
    id: i32,
    rc: &RECT,
    font: HFONT,
) -> HWND {
    let hinst = crate::app::module_handle();
    let cls = wide(class);
    let t = wide(text);
    let h = CreateWindowExW(
        ex_style,
        cls.as_ptr(),
        t.as_ptr(),
        style,
        rc.left,
        rc.top,
        (rc.right - rc.left).max(8),
        (rc.bottom - rc.top).max(8),
        parent,
        id as *mut std::ffi::c_void,
        hinst,
        null(),
    );
    if !h.is_null() {
        SendMessageW(h, WM_SETFONT, font as WPARAM, 1);
    }
    h
}

/// 在 `WM_CREATE` 里建所有子控件，并把字体列表灌进去。
unsafe fn create_children(a: &mut App, hwnd: HWND) {
    a.config = ConfigUi::default(); // 上次关闭时清过；这里显式重来一遍更稳
    a.config.hwnd = hwnd;
    // DPI 必须**先**定下来：字体、行高、每一格矩形都从它换挡。
    // 窗口已经建出来了，`GetDpiForWindow` 拿到的是它**所在那块屏**的值 ——
    // 比用系统 DPI 准（面板是摆到光标所在屏底部的，可能不是主屏）。
    a.config.dpi = window_dpi(hwnd).clamp(48, 480) as u32;

    // 界面字体：控件里有大量中文（字体名本身可能就是中文），
    // 默认的「MS Sans Serif」位图字体在中文 + 高 DPI 下又糊又难认。
    // 四类字体（界面 / 粗体 / 列表每行 / 预览）一起按 DPI 建好。
    a.config.rebuild_scaled_fonts("Microsoft YaHei UI");
    let ui = a.config.ui_font;

    // 系统色刷（跟随主题）
    a.config.sel_brush = CreateSolidBrush(GetSysColor(COLOR_HIGHLIGHT));
    a.config.bg_brush = CreateSolidBrush(GetSysColor(COLOR_WINDOW));
    // 色块描边：白色块在白底上、深色块在深底上都会「看不见」，必须有一圈边。
    // 用 GRAYTEXT —— 浅色主题下是深灰（白底可见），深色主题下是中灰（深底可见）。
    a.config.frame_brush = CreateSolidBrush(GetSysColor(COLOR_GRAYTEXT));

    let mut rc: RECT = zeroed();
    let (mut cw, mut ch) = (CLIENT_W, CLIENT_H);
    if GetClientRect(hwnd, &mut rc) != 0 {
        cw = rc.right;
        ch = rc.bottom;
    }

    // ---- 左列（字体列表 / 预览）
    // 这里的矩形只是**占位**：建完控件立刻由 `layout_children` 按客户区重算一遍。
    let lc = RECT { left: PAD, top: PAD, right: PAD + LIST_W, bottom: PAD + 20 };
    // 数量要等字体枚举完才知道，先建出来占位，后面 `SetWindowTextW` 补上
    a.config.lbl_font_title = make_child(
        hwnd,
        "STATIC",
        0,
        "字体：",
        WS_CHILD | WS_VISIBLE,
        0,
        &lc,
        ui,
    );
    let lp = RECT { left: PAD, top: PAD + 20, right: PAD + LIST_W, bottom: PAD + 40 };
    // 句柄必须留：DPI 变了要重发 `WM_SETFONT`，丢了这个就它一个还是旧字号。
    a.config.lbl_preview =
        make_child(hwnd, "STATIC", 0, "预览：", WS_CHILD | WS_VISIBLE, 0, &lp, ui);

    let ll = RECT { left: PAD, top: PAD + 26, right: PAD + LIST_W, bottom: PAD + 300 };
    let list = make_child(
        hwnd,
        "LISTBOX",
        WS_EX_CLIENTEDGE,
        "",
        WS_CHILD
            | WS_VISIBLE
            | WS_VSCROLL
            // windows-sys 里 LBS_* / BS_* 是 i32，而 CreateWindowExW 收 u32 —— 逐个转
            | LBS_NOTIFY as u32
            | LBS_OWNERDRAWFIXED as u32
            | LBS_HASSTRINGS as u32
            | LBS_NOINTEGRALHEIGHT as u32,
        ID_FONT_LIST,
        &ll,
        ui,
    );
    a.config.list = list;
    // owner-draw 固定行高：0 表示「所有行同一高度」
    SendMessageW(list, LB_SETITEMHEIGHT, 0, a.config.sp(ITEM_H) as LPARAM);

    let lb = RECT { left: PAD, top: PAD, right: PAD + BTN_W_FONT_DEFAULT, bottom: PAD + BTN_H };
    a.config.btn_font_default = make_child(
        hwnd,
        "BUTTON",
        0,
        "恢复默认字体",
        WS_CHILD | WS_VISIBLE | BS_PUSHBUTTON as u32,
        ID_BTN_FONT_DEFAULT,
        &lb,
        ui,
    );

    // 切页按钮：与「恢复默认字体」同一行（坐标在 `layout_children` 里算）
    a.config.btn_page = make_child(
        hwnd,
        "BUTTON",
        0,
        "灵动岛设置 ›",
        WS_CHILD | WS_VISIBLE | BS_PUSHBUTTON as u32,
        ID_BTN_PAGE,
        &lb,
        ui,
    );

    // ---- 设置区：表格说几行就几行，坐标由 `slots()` 算
    //
    // **两页都建**（另一页先隐藏）。理由见 `Ctl::page`：销毁重建会让 id 与
    // `ctls` 下标的关系在两步之间变，而自检是拿 id 点的。
    let k = a.config.scale();
    for page in Page::ALL {
        for slot in slots(cw, ch, k, page) {
            let id = ID_SETTINGS_BASE + a.config.ctls.len() as i32;
            let (class, style) = match slot.role {
                Role::Check => ("BUTTON", WS_CHILD | WS_VISIBLE | BS_AUTOCHECKBOX as u32),
                Role::Radio => ("BUTTON", WS_CHILD | WS_VISIBLE | BS_AUTORADIOBUTTON as u32),
                Role::NumDown | Role::NumUp | Role::ColorNext | Role::Menu => {
                    ("BUTTON", WS_CHILD | WS_VISIBLE | BS_PUSHBUTTON as u32)
                }
                Role::Close => ("BUTTON", WS_CHILD | WS_VISIBLE | BS_DEFPUSHBUTTON as u32),
                Role::NumVal | Role::ColorName => ("STATIC", WS_CHILD | WS_VISIBLE | SS_CENTER),
                Role::Label => ("STATIC", WS_CHILD | WS_VISIBLE),
                // 分组标题和色块没有控件，自己在 `paint` 里画
                Role::Sec | Role::ColorSwatch => ("", 0),
            };
            let hwnd_ctl = if class.is_empty() {
                null_mut()
            } else {
                make_child(hwnd, class, 0, slot.text, style, id, &slot.rc, ui)
            };
            a.config.ctls.push(Ctl {
                id,
                hwnd: hwnd_ctl,
                role: slot.role,
                cmd: slot.cmd,
                cmd2: slot.cmd2,
                text: slot.text,
                rc: slot.rc,
                page,
            });
        }
    }

    // ---- 灌字体列表
    a.config.items = enumerate_cjk_fonts();
    let item_px = a.config.sp(ITEM_PX);
    for face in &a.config.items {
        let w = wide(face);
        SendMessageW(list, LB_ADDSTRING, 0, w.as_ptr() as LPARAM);
        a.config.item_fonts.push(gfx::make_font(item_px, FW_NORMAL, &w));
    }
    SendMessageW(list, LB_SETITEMHEIGHT, 0, a.config.sp(ITEM_H) as LPARAM);
    // 数量现在才准
    let title = wide(&format!("字体：仅列含中文的字体，共 {} 个", a.config.items.len()));
    SetWindowTextW(a.config.lbl_font_title, title.as_ptr());

    layout_children(&mut a.config, cw, ch);
    sync_panel(a);
}

/// 让面板整体回到「与 `App` 一致」：列表选中项、预览字体、每个控件的显示值。
///
/// **任何一次改动之后都要调它**。控件不自己记状态，全部从 `cfg` 回读 ——
/// 于是「改了 A 顺带把 B 也改了」这种情况（比如切竖版把跑马灯降级）在面板上
/// 一定看得见，不会出现界面和实际不一致。
/// 按 `c.page` 决定哪些控件可见，并更新切页按钮上的字。
///
/// 两页的控件是**同时存在**的，切页只是换一副面孔（`ShowWindow`）。
/// 分组标题与色块是自绘的，它们没有控件，靠整窗 `InvalidateRect` 换 —— 所以
/// 切页之后必须重画，否则上一页的标题会留在屏幕上。
fn apply_page(c: &mut ConfigUi) {
    if c.hwnd.is_null() {
        return;
    }
    let page = c.page;
    unsafe {
        for ctl in &c.ctls {
            if ctl.hwnd.is_null() {
                continue;
            }
            ShowWindow(ctl.hwnd, if ctl.page == page { SW_SHOW } else { SW_HIDE });
        }
        if !c.btn_page.is_null() {
            let t = wide(page.switch_label());
            SetWindowTextW(c.btn_page, t.as_ptr());
        }
    }
}

fn sync_panel(a: &mut App) {
    if !a.config.is_open() {
        return;
    }
    apply_page(&mut a.config);
    let face = a.font_face().to_string();
    if let Some(i) = a.config.items.iter().position(|f| f.eq_ignore_ascii_case(&face)) {
        unsafe { SendMessageW(a.config.list, LB_SETCURSEL, i, 0) };
    }
    a.config.rebuild_preview_font(&face);
    refresh_widgets(a);
    unsafe { InvalidateRect(a.config.hwnd, null(), 1) };
}

/// 按 `cfg` 重写每个控件的显示状态：勾选态、可用性、动态文字。
fn refresh_widgets(a: &App) {
    for c in &a.config.ctls {
        if c.hwnd.is_null() {
            continue;
        }
        unsafe {
            match c.role {
                Role::Check => {
                    let want = if read_bool(a, c.cmd) { BST_CHECKED as usize } else { 0 };
                    SendMessageW(c.hwnd, BM_SETCHECK, want, 0);
                }
                Role::Radio => {
                    let want = if read_radio(a, c.cmd) { BST_CHECKED as usize } else { 0 };
                    SendMessageW(c.hwnd, BM_SETCHECK, want, 0);
                    EnableWindow(c.hwnd, if ctl_enabled(a, c) { 1 } else { 0 });
                }
                _ => {}
            }
            if let Some(t) = ctl_expected_text(a, c) {
                let w = wide(&t);
                SetWindowTextW(c.hwnd, w.as_ptr());
            }
        }
    }
}

/// 处理一次「设置区控件被点击」。
///
/// 复选框按**控件自己的新勾选态**和 `cfg` 比：只有真的要变才发命令。
/// 这样即使 `cfg` 被别处改过（热键 / 菜单），点一下也能正确回到用户想要的状态，
/// 而不是「翻一次」。
unsafe fn on_setting_click(a: &mut App, id: i32) -> bool {
    let Some(c) = a.config.by_id(id).copied() else { return false };
    match c.role {
        Role::Check => {
            let want = (SendMessageW(c.hwnd, BM_GETCHECK, 0, 0) as u32) == BST_CHECKED;
            if read_bool(a, c.cmd) != want {
                on_menu(a, c.cmd);
            }
        }
        Role::Radio => on_menu(a, c.cmd),
        Role::NumDown | Role::NumUp | Role::ColorNext | Role::Menu => on_menu(a, c.cmd),
        Role::Close => {
            // **必须走 `close()`，不能自己抄一遍 `free_resources` + `DestroyWindow`。**
            // 这条路径以前抄漏了最后一步 `release_owned_after_destroy()`：
            // 三个色刷（`sel_brush` / `bg_brush` / `frame_brush`）在
            // `free_resources` 里被挪进 `pending` 等着窗口销毁后删，而这里
            // 销毁完就 return 了 —— 于是**每点一次关闭按钮漏 8~9 个 GDI 句柄**
            // （3 个色刷 + 2 个窗口图标及其自带位图，`--probe` 实测连点四轮
            // 140→148→157→166）。
            //
            // `--probe` 里那条「开关两轮不涨句柄」抓不到它：那条走的是
            // `config_ui::close()`，永远干净。所以那边另加了一条**点按钮**的断言
            // （`test_click_close`），路径不同，缺陷只在前一条路上。
            close(a);
            return true;
        }
        _ => {}
    }
    sync_panel(a);
    // 列表 / 预览 / 色块之外的东西不用管：`sync_panel` 已经整窗 invalidate 了
    true
}

// ---------------------------------------------------------------- 自检入口

/// **仅供自检**：把列表选中项设到 `i`，并**走与用户点击完全相同的那条路**应用它
/// （`LB_SETCURSEL` + `WM_COMMAND` / `LBN_SELCHANGE`）。
///
/// 直接改 `cfg.font` 不行 —— 要验的正是「换字体 → 重建预览字体 → 重画预览区」
/// 这条链路，绕过任何一环，断言就抓不到「重画前没清底」这类 bug。
pub fn test_select(a: &mut App, i: usize) {
    unsafe {
        let list = a.config.list;
        if list.is_null() || a.config.hwnd.is_null() {
            return;
        }
        SendMessageW(list, LB_SETCURSEL, i, 0);
        let wp = ((LBN_SELCHANGE as usize) << 16) | (ID_FONT_LIST as usize);
        SendMessageW(a.config.hwnd, WM_COMMAND, wp, list as LPARAM);
    }
}

/// **仅供自检**：面板上「点一下会发命令」的控件，按其命令码列出（屏幕顺序）。
pub fn interactive_cmds(a: &App) -> Vec<u32> {
    a.config
        .ctls
        .iter()
        .filter(|c| c.role.interactive() && c.cmd != 0)
        .map(|c| c.cmd)
        .collect()
}

/// **仅供自检**：切到另一页，走的与点鼠标**完全相同**的那条路
/// （`WM_COMMAND` + `ID_BTN_PAGE`，而不是直接改 `page` 字段）。
pub fn test_page_switch(a: &mut App) {
    unsafe {
        if a.config.hwnd.is_null() {
            return;
        }
        let wp = ((BN_CLICKED as usize) << 16) | (ID_BTN_PAGE as usize);
        SendMessageW(a.config.hwnd, WM_COMMAND, wp, 0);
    }
}

/// **仅供自检**：当前**可见**的设置控件个数（`IsWindowVisible`，不是自建标记）。
///
/// 分页的全部保证就是「两页的控件都建出来了，但同时只有一页可见」。用系统的
/// 可见性而不是自己记一个 `page` 字段：自建标记和 `ShowWindow` 可以各走一路，
/// 而这两路一旦分叉，症状是「点了切页，界面没变」。
pub fn visible_ctl_count(a: &App) -> usize {
    a.config
        .ctls
        .iter()
        .filter(|c| !c.hwnd.is_null() && unsafe { IsWindowVisible(c.hwnd) } != 0)
        .count()
}

/// **仅供自检**：真正建出来的控件（有窗口句柄的那些）总数。
///
/// 与 `visible_ctl_count` 配对用来断言「两页恰好把控件分完」：
/// 可见数之和 == 有句柄的控件数，说明**没有控件落在两页之外**、也没有
/// 同一控件在两页里各算一次。
pub fn windowed_ctl_count(a: &App) -> usize {
    a.config.ctls.iter().filter(|c| !c.hwnd.is_null()).count()
}

/// **仅供自检**：当前页的页号（0 = 挂件页，1 = 灵动岛页）。
pub fn current_page(a: &App) -> u8 {
    match a.config.page {
        Page::Widget => 0,
        Page::Island => 1,
    }
}

/// **仅供自检**：点一下「命令码为 `cmd` 的那个控件」。
///
/// 用 `BM_CLICK` 而不是自己发 `WM_COMMAND` —— 它会把按钮的勾选态 / 单选态也一并
/// 翻过去，然后才通知父窗口，跟真人点鼠标走的是同一条路。返回 `false` 表示
/// 面板上没有这条命令的控件（断言要能发现这一点，不能静默当成「点过了」）。
pub fn test_click_cmd(a: &mut App, cmd: u32) -> bool {
    let Some(c) = a.config.ctls.iter().find(|c| c.role.interactive() && c.cmd == cmd).copied()
    else {
        return false;
    };
    if a.config.hwnd.is_null() || c.hwnd.is_null() {
        return false;
    }
    unsafe { SendMessageW(c.hwnd, BM_CLICK, 0, 0) };
    true
}

/// **仅供自检**：点一下面板上那个「关闭」按钮。
///
/// 和 [`test_click_cmd`] 一样用 `BM_CLICK`（真人点鼠标就是这条路：按钮
/// wndproc → `WM_COMMAND`/`BN_CLICKED` → `on_setting_click`），但它**必须单独
/// 存在**：`config_ui::close()` 是「程序自己关窗」那条路，而关闭按钮走的是
/// `on_setting_click` 的 `Role::Close` 分支 —— 两条路各写一遍释放逻辑，
/// 就一定会有一边漏。历史上漏的正是按钮这一边（3 个刷子 + 2 个图标）。
///
/// 返回窗口是否真的关掉了（`false` = 面板上找不到关闭按钮，或点完窗还在）。
pub fn test_click_close(a: &mut App) -> bool {
    let Some(c) = a.config.ctls.iter().find(|c| matches!(c.role, Role::Close)) else {
        return false;
    };
    let (hwnd, btn) = (a.config.hwnd, c.hwnd);
    if hwnd.is_null() || btn.is_null() {
        return false;
    }
    unsafe {
        SendMessageW(btn, BM_CLICK, 0, 0);
        // `DestroyWindow` 是同步的：`SendMessageW` 返回时窗口已经没了。
        // 用 `IsWindow` 复核而不是信 `cfg.hwnd` —— 后者被 `free_resources`
        // 提前清空了，拿它判断等于自己证明自己。
        IsWindow(hwnd) == 0 && !a.config.is_open()
    }
}

/// **仅供自检**：`cmd` 的「反命令」—— 再点一下就能回到原值的那条。
///
/// * 数值行：`−` ↔ `+`（走它们各自那条命令）
/// * 复选框 / 单选：它自己（再点一次 = 取消勾选 / 保持选中）
/// * 颜色（循环换色）：没有反命令，返回 `None`
pub fn inverse_cmd(a: &App, cmd: u32) -> Option<u32> {
    let c = a.config.ctls.iter().find(|c| c.role.interactive() && c.cmd == cmd)?;
    match c.role {
        Role::NumDown | Role::NumUp => Some(c.cmd2),
        Role::Check | Role::Radio => Some(c.cmd),
        _ => None,
    }
}

/// **仅供自检**：面板上有没有哪个控件的显示和 `cfg` 对不上。
///
/// 返回第一个不一致的描述。这是「控件状态从 `cfg` 回读」这条约定的**唯一**判据 ——
/// 它一红就说明有控件在撒谎（新建时没初始化 / 改完没刷新 / 读错了字段）。
pub fn widget_mismatch(a: &App) -> Option<String> {
    for c in &a.config.ctls {
        if c.hwnd.is_null() {
            continue;
        }
        match c.role {
            Role::Check | Role::Radio => {
                let want = if c.role == Role::Check {
                    read_bool(a, c.cmd)
                } else {
                    read_radio(a, c.cmd)
                };
                let got = unsafe { SendMessageW(c.hwnd, BM_GETCHECK, 0, 0) } as u32 == BST_CHECKED;
                if want != got {
                    return Some(format!(
                        "「{}」勾选态：显示 {} / `cfg` {}",
                        c.text, got, want
                    ));
                }
                let en = unsafe { IsWindowEnabled(c.hwnd) } != 0;
                if en != ctl_enabled(a, c) {
                    return Some(format!("「{}」可用性：显示 {} / 应为 {}", c.text, en, ctl_enabled(a, c)));
                }
            }
            _ => {
                if let Some(want) = ctl_expected_text(a, c) {
                    let got = window_text(c.hwnd);
                    if got != want {
                        return Some(format!("「{}」文字：显示「{}」/ 应为「{}」", c.text, got, want));
                    }
                }
            }
        }
    }
    None
}

/// **仅供自检**：预览区三行样例在当前字体下，有没有哪一行比预览框还宽。
///
/// 返回第一处超宽的描述（含实测宽度和可用宽度）。
///
/// 这条断言的靶子是**真发生过的那个 bug**：26px 的「千里之行，始于足下。 —— 老子」
/// 比 340px 的预览框还宽，尾巴直接压到右边的设置区上。修法有两层 ——
/// 句子改短（用户看得见的部分）+ 绘制时 `ETO_CLIPPED` 裁到框内（兜底）。
/// 而这条断言守的是第一层：**样例文字必须真的量得下**。
/// 只留裁剪不留断言的话，句子写长了画面上就是「字被切了一半」，
/// 没人会发现 —— 那正是「断言必须能红」的意义。
pub fn preview_overflow(a: &App) -> Option<String> {
    if !a.config.is_open() {
        return None;
    }
    unsafe {
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return None;
        }
        let box_w = a.config.preview_rc.right - a.config.preview_rc.left - 12;
        let mut bad = None;
        for (text, big) in PREVIEW_LINES.iter() {
            let f = if *big { a.config.preview_font } else { a.config.ui_font };
            if f.is_null() {
                continue;
            }
            let old = SelectObject(dc, f as HGDIOBJ);
            let w = wide(text);
            let mut sz: SIZE = zeroed();
            let ok = GetTextExtentPoint32W(dc, w.as_ptr(), (w.len() - 1) as i32, &mut sz) != 0;
            SelectObject(dc, old);
            if ok && sz.cx > box_w && bad.is_none() {
                bad = Some(format!(
                    "「{}」实测 {}px > 可用 {}px",
                    text, sz.cx, box_w
                ));
            }
        }
        DeleteDC(dc);
        bad
    }
}

/// **仅供自检 / 截图**：把面板整体按 `App` 现在的状态刷一遍
/// （列表选中项、预览字体、每个控件的值）。窗口没开时什么都不做。
///
/// 「面板显示 == `cfg` 真实状态」这条约定在运行期由 `on_setting_click` 保证；
/// 但只要还有别的入口能改 `cfg`（磁贴菜单、热键、从磁盘重载），
/// 就需要一个「无条件再对齐一次」的出口 —— 就是它。
pub fn resync(a: &mut App) {
    sync_panel(a);
}

/// **仅供自检**：设置区控件的数量（含自己画的分组标题、色块）。
pub fn ctl_count(a: &App) -> usize {
    a.config.ctls.len()
}

/// **仅供 `--clicktest` / `--probe`**：模拟「把面板拖到一块 DPI 不同的屏上」。
///
/// 真机上验这一步要两块 DPI 不同的显示器，自动化做不到；但 `WM_DPICHANGED`
/// 的语义就是「系统告诉你新 DPI + 一个新窗口矩形」，所以可以自己发一条。
/// 关键是**走真正的窗口过程**（`config_proc` → 重建字体 → 换挡布局），
/// 而不是去调布局函数 —— 后者已经被单元级断言覆盖，这里要验的是接线。
///
/// 建议矩形按**实测边框**反推：这是合成 `WM_DPICHANGED` 与真实换屏的区别 ——
/// 测试没有真的把窗口搬到另一块屏，系统不会重算非客户区，`窗口宽 - 客户区宽`
/// 在 100% / 150% / 200% 下始终是同一组物理像素。拿目标 DPI 的理论边框去算
/// 反而会多留一截，客户区变成 1215 而不是 1200。
///
/// 滚动条用 `SIF_DISABLENOSCROLL` 常驻，因此这 17px 也稳定地包含在 `fx` 里，
/// 不会再出现「上一档有滚动条、下一档没有」的抖动。
///
/// 返回换挡后的客户区尺寸 `(w, h)`；窗口没开时返回 `None`。
pub fn test_dpi_change(a: &mut App, pct: u32) -> Option<(i32, i32)> {
    let hwnd = a.config.hwnd;
    if hwnd.is_null() {
        return None;
    }
    let mut win: RECT = unsafe { zeroed() };
    let mut cli: RECT = unsafe { zeroed() };
    unsafe {
        if GetWindowRect(hwnd, &mut win) == 0 || GetClientRect(hwnd, &mut cli) == 0 {
            return None;
        }
    }
    // 仅用于 trace：看看当前窗口 / 客户区差多少。
    let fx = (win.right - win.left) - cli.right;
    let fy = (win.bottom - win.top) - cli.bottom;
    let k = pct.clamp(48, 480) as f32 / 100.0;
    let ww = (CLIENT_W as f32 * k).round() as i32 + fx;
    let wh = (CLIENT_H as f32 * k).round() as i32 + fy;
    trace(
        "cfg",
        &format!(
            "test_dpi_change pct={pct} win={}x{} cli={}x{} fx={fx} fy={fy} → {ww}x{wh}",
            win.right - win.left,
            win.bottom - win.top,
            cli.right,
            cli.bottom
        ),
    );
    // 建议矩形保持左上角不动（挪位会看起来像面板自己漂移了）
    let rc = RECT {
        left: win.left,
        top: win.top,
        right: win.left + ww,
        bottom: win.top + wh,
    };
    // wParam = MAKELONG(新DPI, 新DPI)，高字 / 低字都是 96 基准的原始值
    let raw = raw_dpi(pct) as usize;
    unsafe {
        SendMessageW(
            hwnd,
            WM_DPICHANGED,
            raw | (raw << 16),
            &rc as *const RECT as LPARAM,
        );
    }
    test_client(a)
}

/// **仅供自检**：面板当前 DPI 百分比（100 = 96 dpi）。
pub fn test_dpi(a: &App) -> u32 {
    a.config.dpi
}

/// **仅供自检**：面板客户区尺寸。
pub fn test_client(a: &App) -> Option<(i32, i32)> {
    let hwnd = a.config.hwnd;
    if hwnd.is_null() {
        return None;
    }
    let mut rc: RECT = unsafe { zeroed() };
    if unsafe { GetClientRect(hwnd, &mut rc) } == 0 {
        return None;
    }
    Some((rc.right, rc.bottom))
}

/// **仅供自检**：把面板压到「排不下」的高度，再真发一条 `WM_VSCROLL(SB_BOTTOM)`，
/// 返回 `(滚动前内容底, 滚动后内容底, 客户区高)`。
///
/// 窄屏 / 高 DPI 下用户拿不到完整高度时，最后一行不能既排不下又滚不到 ——
/// 那等于从界面上消失。这里走真实消息路径，不直接改 `scroll` 字段。
pub fn test_scroll_to_bottom(a: &mut App) -> Option<(i32, i32, i32)> {
    let hwnd = a.config.hwnd;
    if hwnd.is_null() {
        return None;
    }
    let mut win: RECT = unsafe { zeroed() };
    let mut cli: RECT = unsafe { zeroed() };
    unsafe {
        if GetWindowRect(hwnd, &mut win) == 0 || GetClientRect(hwnd, &mut cli) == 0 {
            return None;
        }
        let ch = (MIN_TRACK_H / 2).max(a.config.sp(ROW_H) * 4);
        let fy = (win.bottom - win.top) - cli.bottom;
        if SetWindowPos(
            hwnd,
            null_mut(),
            win.left,
            win.top,
            win.right - win.left,
            ch + fy,
            SWP_NOZORDER | SWP_NOACTIVATE,
        ) == 0
        {
            return None;
        }
    }
    let content_bottom = |a: &App| {
        a.config
            .ctls
            .iter()
            .filter(|c| !c.hwnd.is_null())
            .map(|c| c.rc.bottom)
            .max()
            .unwrap_or(0)
    };
    let before = content_bottom(a);
    unsafe { SendMessageW(hwnd, WM_VSCROLL, SB_BOTTOM as WPARAM, 0) };
    let after = content_bottom(a);
    let ch = test_client(a)?.1;
    Some((before, after, ch))
}

/// **仅供自检**：设置区每个控件当前的矩形（客户端坐标，物理像素）。
pub fn test_ctl_rects(a: &App) -> Vec<RECT> {
    a.config
        .ctls
        .iter()
        .filter(|c| !c.hwnd.is_null())
        .map(|c| c.rc)
        .collect()
}

/// **仅供自检**：`cmd` 对应的那个单选项此刻是否被选中（读的是 `cfg`，不是控件）。
pub fn radio_selected(a: &App, cmd: u32) -> bool {
    read_radio(a, cmd)
}

/// **仅供自检**：这条命令是不是单选项。
pub fn is_radio(a: &App, cmd: u32) -> bool {
    a.config
        .ctls
        .iter()
        .any(|c| c.role == Role::Radio && c.cmd == cmd)
}

/// **仅供自检**：这条命令是不是数值行的「−」。
///
/// 自检不单独点「−」，而是点同一行的「+」再点它的反向（= 这条「−」）——
/// 基线值正好在下界上的项（格言字距 0）点「−」会**合法地**什么都不改，
/// 单独点它就没法区分「没接上」和「本来就在边界上」。
pub fn is_num_down(a: &App, cmd: u32) -> bool {
    a.config
        .ctls
        .iter()
        .any(|c| c.role == Role::NumDown && c.cmd == cmd)
}

/// **仅供自检**：这条命令属于表格里的哪一行（失败信息里要说人话）。
///
/// 从**表格**里查而不是从控件里查：数值行的 `−` / `+` 两个控件自己的文字就是
/// 「−」「+」，拿它拼错误信息等于没说是什么控件坏了。
pub fn cmd_label(cmd: u32) -> String {
    for w in Page::ALL.iter().flat_map(|p| table(*p)) {
        if w.cmd == cmd || w.cmd2 == cmd {
            return w.text.to_string();
        }
    }
    format!("#{}", cmd)
}

/// **仅供自检**：某个颜色行的色块矩形（客户端坐标）。用来断言「色块真的跟着换色」。
pub fn swatch_rect(a: &App, cmd: u32) -> Option<RECT> {
    a.config
        .ctls
        .iter()
        .find(|c| c.role == Role::ColorSwatch && c.cmd == cmd)
        .map(|c| c.rc)
}

/// **仅供自检**：整张表在**最小窗口尺寸**下排完之后的底部余量（px）。
///
/// 返回 `None` = 最下面一行会被窗口底边切掉。面板没有滚动条，切掉就是看不见 ——
/// 而「加了两个控件之后最后一行跑出窗口」是这张表最容易犯的错，所以在自检里钉死。
/// **仅供自检**：在最窄宽度下把所有行排完，客户区**至少**需要多高。
///
/// `MIN_TRACK_H` 是写死的，而表格是流式的 —— 每往 `table()` 里加一行设置，
/// 需要的就多一截。硬编码常量的失败模式是「界面上最后一行被切掉」，而它
/// 不会报错、不崩、probe 也过，只能靠肉眼看出来。
/// 把需求高度算出来交给断言，加行的人就会被逼着同步常量。
pub fn plan_min_height() -> i32 {
    // **两页取最高**：分页的意义就是各自排、按最高的那页定窗口高度。
    // 只看当前页的话，切到页 B 才会发现最后一行被切掉。
    Page::ALL
        .iter()
        .map(|p| {
            PAD + slots(MIN_TRACK_W, MIN_TRACK_H, 1.0, *p)
                .iter()
                .map(|s| s.rc.bottom)
                .max()
                .unwrap_or(0)
        })
        .max()
        .unwrap_or(0)
}

/// **仅供自检**：当前最小窗口高度比需求高多少（负数 = 排不下）。
pub fn plan_height_slack() -> i32 {
    MIN_TRACK_H - plan_min_height()
}

/// **仅供自检**：把 `MIN_TRACK_H` 念出来，方便和 `plan_min_height()` 对照。
pub fn min_track_h() -> i32 {
    MIN_TRACK_H
}

/// **仅供自检**：按给定 UI 倍率 k（1.0 = 100%）排一遍，返回每个控件的矩形。
///
/// 客户区按「最小客户区 × k」给 —— 这正是跨屏拖动后窗口该有的样子
/// （系统建议的矩形保持逻辑尺寸不变）。断言拿它验两件事：
/// 放大后**每个矩形恰好等比**（只缩终点不解分段的写法会在这里露馅），
/// 且**仍然没有交叠**（格子不会互相压住）。
pub fn plan_rects_at(k: f32) -> Vec<RECT> {
    let cw = (MIN_TRACK_W as f32 * k).round() as i32;
    let ch = (MIN_TRACK_H as f32 * k).round() as i32;
    slots(cw, ch, k, Page::Widget).into_iter().map(|s| s.rc).collect()
}

/// **仅供自检**：按给定 UI 倍率排完之后，客户区至少需要多高（物理像素）。
pub fn plan_need_height_at(k: f32) -> i32 {
    // 两页都排，取更高的一页（与 `plan_min_height` 同一口径）
    let cw = (MIN_TRACK_W as f32 * k).round() as i32;
    let ch = (MIN_TRACK_H as f32 * k).round() as i32;
    Page::ALL
        .iter()
        .map(|p| {
            let bottom = slots(cw, ch, k, *p)
                .iter()
                .map(|s| s.rc.bottom)
                .max()
                .unwrap_or(0);
            bottom + (PAD as f32 * k).round() as i32
        })
        .max()
        .unwrap_or(0)
}

/// **仅供自检**：布局里有没有两格**矩形交叠**。
///
/// 这是「表格即规格」这条路上最容易犯、又最难肉眼发现的错：换行少算一次，
/// 分组标题就落在上一段的最后一行上（标题文字和控件叠在一起）。
/// 判据是逐对求交 —— 几十个矩形两两比较，成本可以忽略，但能挡住整类错误。
/// （写这条断言之前，上面那个 bug 是靠手动打印坐标才发现的。教训：能自动查的
/// 事情不要靠眼睛。）
pub fn plan_overlaps() -> Option<String> {
    // 逐页查。跨页的矩形**必然**重叠（两页都从同一个 y 起排），那不是缺陷。
    for p in Page::ALL {
        if let Some(m) = overlaps_in(&slots(CLIENT_W, CLIENT_H, 1.0, p)) {
            return Some(m);
        }
    }
    None
}

/// **仅供自检**：按给定 UI 倍率检查矩形交叠。
///
/// 缩放本身不该制造交叠 —— 但「只缩终点、不缩分段」这种写法（比如标签宽
/// 74 逻辑、按钮宽 26 逻辑，最后只把整格宽度乘 2）会让两者在 200% 屏上
/// 压到一起，而 100% 下完全正常。所以每个倍率都得排一遍。
pub fn plan_overlaps_at(k: f32) -> Option<String> {
    let cw = (MIN_TRACK_W as f32 * k).round() as i32;
    let ch = (MIN_TRACK_H as f32 * k).round() as i32;
    for p in Page::ALL {
        if let Some(m) = overlaps_in(&slots(cw, ch, k, p)) {
            return Some(m);
        }
    }
    None
}

fn overlaps_in(all: &[Slot]) -> Option<String> {
    let name = |s: &Slot| -> String {
        match s.role {
            Role::Sec => format!("标题「{}」", s.text),
            Role::Check | Role::Radio | Role::Label | Role::Menu | Role::Close => {
                s.text.to_string()
            }
            Role::NumDown => format!("{} 的「−」", cmd_label(s.cmd)),
            Role::NumUp => format!("{} 的「+」", cmd_label(s.cmd)),
            Role::NumVal => format!("{} 的值", cmd_label(s.cmd)),
            Role::ColorSwatch => format!("{} 的色块", cmd_label(s.cmd)),
            Role::ColorName => format!("{} 的色名", cmd_label(s.cmd)),
            Role::ColorNext => format!("{} 的「改」", cmd_label(s.cmd)),
        }
    };
    for (i, a) in all.iter().enumerate() {
        for b in all.iter().skip(i + 1) {
            let ox = a.rc.left.max(b.rc.left) < a.rc.right.min(b.rc.right);
            let oy = a.rc.top.max(b.rc.top) < a.rc.bottom.min(b.rc.bottom);
            if ox && oy {
                return Some(format!("{} 与 {} 的矩形交叠", name(a), name(b)));
            }
        }
    }
    None
}

/// **仅供自检**：抓回设置面板**预览区**的像素，用来断言「连续换字体后不叠字」。
///
/// `PrintWindow(PW_RENDERFULLCONTENT)` 读的是窗口**已经合成好的表面**，不会替我们
/// 重走一遍 WM_PAINT —— 所以「没擦底就往上画」留下的残影，在这里是看得见的。
/// 返回 `(像素, 宽, 高)`；窗口没开或抓不回来时返回 `None`（调用方应按 INFO 处理，
/// 不假装验过）。
pub fn capture_preview(a: &App) -> Option<(Vec<u32>, i32, i32)> {
    capture_rect(a, a.config.preview_rc)
}

/// **仅供自检**：抓回设置面板**整个客户区**的像素。
pub fn capture_client(a: &App) -> Option<(Vec<u32>, i32, i32)> {
    let mut rc: RECT = unsafe { zeroed() };
    unsafe {
        if GetClientRect(a.config.hwnd, &mut rc) == 0 {
            return None;
        }
    }
    capture_rect(a, rc)
}

fn capture_rect(a: &App, r: RECT) -> Option<(Vec<u32>, i32, i32)> {
    if !a.config.is_open() {
        return None;
    }
    unsafe {
        let hwnd = a.config.hwnd;
        let mut wr: RECT = zeroed();
        if GetWindowRect(hwnd, &mut wr) == 0 {
            return None;
        }
        let (ww, wh) = (wr.right - wr.left, wr.bottom - wr.top);
        if ww <= 0 || wh <= 0 {
            return None;
        }
        // 客户区原点 → 窗口坐标（PrintWindow 的像素用的是窗口坐标系）
        let mut org = POINT { x: 0, y: 0 };
        MapWindowPoints(hwnd, null_mut(), &mut org, 1);
        let (ox, oy) = (org.x - wr.left, org.y - wr.top);

        let (pw, ph) = (r.right - r.left, r.bottom - r.top);
        if pw <= 0 || ph <= 0 {
            return None;
        }
        let full = crate::gfx::capture_window(hwnd, ww, wh)?;
        if full.len() < (ww * wh) as usize {
            return None;
        }
        let mut out = Vec::with_capacity((pw * ph) as usize);
        for y in 0..ph {
            for x in 0..pw {
                let (wx, wy) = (ox + r.left + x, oy + r.top + y);
                if wx < 0 || wy < 0 || wx >= ww || wy >= wh {
                    out.push(0);
                } else {
                    out.push(full[(wy * ww + wx) as usize]);
                }
            }
        }
        Some((out, pw, ph))
    }
}

/// 读控件现在的文字（`widget_mismatch` 用）
fn window_text(h: HWND) -> String {
    unsafe {
        let mut buf = [0u16; 256];
        let n = GetWindowTextW(h, buf.as_mut_ptr(), buf.len() as i32);
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }
}

// ---------------------------------------------------------------- 绘制

/// 一行文字画在 `(x, y)`（左上角）。
unsafe fn text_out(dc: HDC, x: i32, y: i32, s: &str) {
    let w = wide(s);
    ExtTextOutW(dc, x, y, 0, null(), w.as_ptr(), (w.len() - 1) as u32, null());
}

/// 同上，但把像素**裁在 `clip` 之内**。
///
/// 预览区是一块「视口」：里面的字再长也不许越出边框。真出过事 ——
/// 26px 的「千里之行，始于足下。 —— 老子」比 340px 的预览框还宽，
/// 尾巴直接压到右边设置区上（`--probe` 的 `preview_spill` 就是为它写的）。
/// 光把句子改短是治标：用户换个更宽的字体（或把手写体调大）又会越界。
unsafe fn text_out_clip(dc: HDC, x: i32, y: i32, s: &str, clip: &RECT) {
    let w = wide(s);
    ExtTextOutW(
        dc,
        x,
        y,
        ETO_CLIPPED,
        clip,
        w.as_ptr(),
        (w.len() - 1) as u32,
        null(),
    );
}

/// `0x00RRGGBB` → `COLORREF`（`0x00BBGGRR`）。内存序和宏定义是反的，这一步不能省。
fn colorref(rgb: u32) -> u32 {
    ((rgb & 0x0000_00FF) << 16) | (rgb & 0x0000_FF00) | ((rgb >> 16) & 0x0000_00FF)
}

/// `WM_DRAWITEM`：列表每一行 —— 用该字体自己的字形渲染。
unsafe fn draw_item(c: &ConfigUi, dis: *const DRAWITEMSTRUCT) {
    let d = &*dis;
    if d.CtlType != ODT_LISTBOX || d.CtlID as i32 != ID_FONT_LIST {
        return;
    }
    let dc = d.hDC;
    let idx = d.itemID as usize;
    let Some(face) = c.items.get(idx) else {
        return;
    };
    let selected = d.itemState & ODS_SELECTED != 0;
    let disabled = d.itemState & ODS_DISABLED != 0;

    // 底色：选中用高亮色，否则用窗口底色把回收来的旧内容盖掉
    let brush = if selected { c.sel_brush } else { c.bg_brush };
    if !brush.is_null() {
        FillRect(dc, &d.rcItem, brush);
    }

    // 行内字体拿不到就退回界面字体（正常情况下不会发生）
    let mut font = c.item_font(idx);
    if font.is_null() {
        font = c.ui_font;
    }
    let old = SelectObject(dc, font as HGDIOBJ);

    SetBkMode(dc, TRANSPARENT);
    SetTextColor(
        dc,
        if disabled || !selected {
            GetSysColor(COLOR_WINDOWTEXT)
        } else {
            GetSysColor(COLOR_HIGHLIGHTTEXT)
        },
    );

    let w = wide(face);
    // 行高 / 字号都随 DPI 变，内边距也必须跟着变；给裁剪矩形是防超长字体名溢出到邻行
    ExtTextOutW(
        dc,
        d.rcItem.left + c.sp(8),
        d.rcItem.top + c.sp(4),
        0,
        &d.rcItem,
        w.as_ptr(),
        (w.len() - 1) as u32,
        null(),
    );

    SelectObject(dc, old);
}

unsafe fn paint(a: &mut App, hwnd: HWND) {
    let mut ps: PAINTSTRUCT = zeroed();
    let dc = BeginPaint(hwnd, &mut ps);

    let app: &App = a;
    let ui = app.config.ui_font;
    let old = SelectObject(dc, ui as HGDIOBJ);
    SetBkMode(dc, TRANSPARENT);
    SetTextColor(dc, GetSysColor(COLOR_WINDOWTEXT));

    // 设置区里只有两种东西需要自己画：分组标题和颜色色块。
    // 其余文字（标签 / 值 / 色号）都是真控件 —— 由系统按主题画，不用管。
    //
    // **必须按页过滤**：这两类没有窗口句柄，`ShowWindow` 管不到它们。
    // 不过滤的症状是「切到灵动岛页，底下还留着版式 / 动效 / 外观 / 操作
    // 四个标题和一堆色块」—— 自绘的东西只能靠这里不画。
    for c in app.config.ctls.iter().filter(|c| c.page == app.config.page) {
        match c.role {
            Role::Sec => {
                let old_f = SelectObject(dc, app.config.bold_font as HGDIOBJ);
                let sh = app.config.sp(SEC_H);
                text_out(dc, c.rc.left, c.rc.top + app.config.sp(2), c.text);
                // 分组线从**标题实测宽度之后**起画（经典 group-header 样式）。
                // 旧实现从行首画到行尾，而线位（top+16）落在 15px 标题字形的
                // 下三分之一处 —— 六个组标题全部呈删除线效果。线必须避开文字：
                // 量一次标题宽度 + 8px 间隙，剩余宽度不足就不画。
                if !app.config.frame_brush.is_null() {
                    let w = wide(c.text);
                    let mut sz: SIZE = zeroed();
                    GetTextExtentPoint32W(dc, w.as_ptr(), w.len() as i32 - 1, &mut sz);
                    let line_l = c.rc.left + sz.cx + app.config.sp(8);
                    if line_l < c.rc.right {
                        let line = RECT {
                            left: line_l,
                            top: c.rc.top + sh - app.config.sp(4),
                            right: c.rc.right,
                            bottom: c.rc.top + sh - app.config.sp(3),
                        };
                        FillRect(dc, &line, app.config.frame_brush);
                    }
                }
                SelectObject(dc, old_f);
            }
            Role::ColorSwatch => {
                let (rgb, _) = color_info(app, c.cmd);
                let br = CreateSolidBrush(colorref(rgb));
                if !br.is_null() {
                    FillRect(dc, &c.rc, br);
                    DeleteObject(br as HGDIOBJ);
                }
                if !app.config.frame_brush.is_null() {
                    FrameRect(dc, &c.rc, app.config.frame_brush);
                }
            }
            _ => {}
        }
    }

    // 预览区**先清底再画**。换一次字体这里就整块重画一次，而重画走的是
    // `InvalidateRect(..., bErase=false)` —— 不擦背景。不清底的话，上一个字体的
    // 字形会原样留在下面，新字体的字叠上去，用户看到的就是「多次换字体后预览区
    // 文字重叠」。这里是自带的兜底：不管调用方怎么 invalidate，画之前先填一遍底色。
    let r = app.config.preview_rc;
    if !app.config.bg_brush.is_null() {
        FillRect(dc, &r, app.config.bg_brush);
    }
    if !app.config.frame_brush.is_null() {
        FrameRect(dc, &r, app.config.frame_brush);
    }

    let pv = app.config.preview_font;
    if !pv.is_null() {
        // 行距按预览字体的**真实**行高算，不写死常数：26px 的中文字体行高普遍在
        // 34~40 之间，写死 36 会让笔画多的标题字（方正大标宋、黑体）上下行贴到一起。
        let old2 = SelectObject(dc, pv as HGDIOBJ);
        let mut tm: TEXTMETRICW = zeroed();
        GetTextMetricsW(dc, &mut tm);
        let step = ((tm.tmHeight + tm.tmExternalLeading) as i32)
            .clamp(app.config.sp(PREVIEW_PX) + app.config.sp(6), app.config.sp(PREVIEW_H - 26) / 2);
        SelectObject(dc, old2);

        for (i, (line, big)) in PREVIEW_LINES.iter().enumerate() {
            let f = if *big { pv } else { ui };
            let old_f = SelectObject(dc, f as HGDIOBJ);
            // 真要越界由 `text_out_clip` 兜住 —— 预览框必须像视口，不能像漏勺
            text_out_clip(
                dc,
                r.left + app.config.sp(6),
                r.top + app.config.sp(4) + step * i as i32,
                line,
                &r,
            );
            SelectObject(dc, old_f);
        }
    }

    SelectObject(dc, old);
    EndPaint(hwnd, &ps);
}

// ---------------------------------------------------------------- 窗口过程

/// `MINMAXINFO` 的最小可跟踪尺寸。
///
/// `windows-sys` 把 `MINMAXINFO` 放在 `Win32_UI_Controls` 之外、且字段名各版本
/// 略有出入；这里只需要里面那几个 `POINT`，按 ABI 自己声明最省事
/// （5 个 `POINT`，共 40 字节，`#[repr(C)]` 逐字段对齐）。
#[repr(C)]
struct MinMaxInfo {
    pt_reserved: POINT,
    pt_max_size: POINT,
    pt_max_position: POINT,
    pt_min_track: POINT,
    pt_max_track: POINT,
}

unsafe extern "system" fn config_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match crate::app::with_app(|a| config_proc_inner(a, hwnd, msg, wparam, lparam)) {
        Some(r) => r,
        None => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn config_proc_inner(
    a: &mut App,
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        // 子控件由 `open()` 在 `CreateWindowExW` 返回后显式创建。
        // 建窗是在 `with_app` 闸门内进行的，嵌套的 WM_CREATE 会被闸门挡掉；
        // 若在这里再建一遍，正常打开时会出现两套控件。
        WM_CREATE => 0,

        WM_SIZE => {
            let mut rc: RECT = zeroed();
            GetClientRect(hwnd, &mut rc);
            layout_children(&mut a.config, rc.right, rc.bottom);
            0
        }

        // 设置区滚动。左列字体列表有自己的滚动条，两者互不干扰：
        // 系统滚动条（lParam == 0）滚的是右侧表格。
        WM_VSCROLL => {
            let mut rc: RECT = zeroed();
            GetClientRect(hwnd, &mut rc);
            let ch = rc.bottom;
            let code = (wparam & 0xFFFF) as i32;
            let line = a.config.sp(ROW_H);
            let page = (ch - line).max(line * 2);
            let target = match code {
                SB_LINEUP => a.config.scroll - line,
                SB_LINEDOWN => a.config.scroll + line,
                SB_PAGEUP => a.config.scroll - page,
                SB_PAGEDOWN => a.config.scroll + page,
                SB_TOP => 0,
                SB_BOTTOM => a.config.content_h,
                SB_THUMBTRACK | SB_THUMBPOSITION => ((wparam >> 16) as i16) as i32,
                _ => a.config.scroll,
            };
            scroll_settings(&mut a.config, ch, target);
            0
        }

        // 滚轮：光标在字体列表上就交给列表（用户想翻字体），否则滚设置区。
        WM_MOUSEWHEEL => {
            let mut pt: POINT = zeroed();
            let mut lr: RECT = zeroed();
            GetCursorPos(&mut pt);
            if !a.config.list.is_null() && GetWindowRect(a.config.list, &mut lr) != 0 {
                if pt.x >= lr.left && pt.x < lr.right && pt.y >= lr.top && pt.y < lr.bottom {
                    return SendMessageW(a.config.list, WM_MOUSEWHEEL, wparam, lparam);
                }
            }
            let mut rc: RECT = zeroed();
            GetClientRect(hwnd, &mut rc);
            let delta = ((wparam >> 16) as i16) as i32;
            let step = a.config.sp(ROW_H) * 3;
            let target = a.config.scroll - delta * step / 120;
            scroll_settings(&mut a.config, rc.bottom, target);
            0
        }

        WM_GETMINMAXINFO => {
            // 常量是**逻辑**客户区尺寸，系统要的是**含标题栏与边框的物理**
            // 跟踪尺寸。三步都不能省：先乘 UI 倍率，再按窗口所在屏的 DPI
            // 换成窗口尺寸。少任一步，用户都能把窗口缩到比规格更小，
            // 而自检按客户区算、看不出来。
            //
            // 优先按窗口所在屏的 DPI 换算：per-monitor aware 进程里，
            // 200% 屏的标题栏比 96 基准高出一倍，拿 96 的结果当上界
            // 会少留一截。
            let (ww, wh) = window_size_for_client(
                MIN_TRACK_W,
                MIN_TRACK_H,
                a.config.scale(),
                raw_dpi(a.config.dpi.max(48)),
            );
            let mm = unsafe { &mut *(lparam as *mut MinMaxInfo) };
            mm.pt_min_track = POINT { x: ww, y: wh };
            // 小屏 / 高 DPI 下「最小尺寸」本身可能比工作区还高。允许窗口再小，
            // 排不下的部分由右侧滚动条兜住 —— 用户至少拿得到一个能操作的窗口。
            let mut mi: MONITORINFO = zeroed();
            mi.cbSize = size_of::<MONITORINFO>() as u32;
            let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            if !hmon.is_null() && GetMonitorInfoW(hmon, &mut mi) != 0 {
                let work_w = (mi.rcWork.right - mi.rcWork.left).max(320);
                let work_h = (mi.rcWork.bottom - mi.rcWork.top).max(240);
                mm.pt_min_track.x = mm.pt_min_track.x.min(work_w);
                mm.pt_min_track.y = mm.pt_min_track.y.min(work_h);
            }
            0
        }

        // 跨屏拖动：系统换发新 DPI，界面必须**整体换挡**（字号 / 行高 / 间距一起）。
        //
        // 不做这件事的后果不是「有点糊」：本进程是 per-monitor aware，
        // 系统不做 DPI 虚拟化 —— 从 100% 屏拖到 200% 屏，窗口面积翻四倍，
        // 而所有物理像素常量不动，界面就缩成左上角一小块，右边三分之二
        // 是空白。反过来（200% → 100%）更糟：控件被窗口边缘直接切掉。
        WM_DPICHANGED => {
            // wParam 低字是 96 基准的原始 DPI（150% 屏 = 144），统一换成百分数。
            let pct = crate::ffi::dpi_pct((wparam & 0xFFFF) as i32) as u32;
            if a.config.dpi != pct {
                a.config.dpi = pct;
                // 字体是按字号建的，GDI 对象不可变 —— 只能整批重建，
                // 再把新字体 `WM_SETFONT` 回每个子控件（旧句柄已销毁）。
                let face = String::from(a.font_face());
                a.config.rebuild_scaled_fonts(&face);
                a.config.retag_fonts();
            }
            // 采纳系统建议的矩形：它是按「保持逻辑尺寸不变」算出来的，
            // 正好等于「客户区还是 CLIENT_W × CLIENT_H 个逻辑像素」。
            let rc = unsafe { &*(lparam as *const RECT) };
            // 系统建议的矩形按「逻辑尺寸不变」算，可能比目标屏工作区还大
            // （200% 缩放下很常见）。先夹进工作区，否则窗口下半截在屏幕外，
            // 用户连滚动条都看不到。夹小之后内容由滚动条兜住。
            let mut mi: MONITORINFO = zeroed();
            mi.cbSize = size_of::<MONITORINFO>() as u32;
            let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            let work = if !hmon.is_null() && GetMonitorInfoW(hmon, &mut mi) != 0 {
                mi.rcWork
            } else {
                RECT { left: 0, top: 0, ..*rc }
            };
            let w = (rc.right - rc.left).min((work.right - work.left).max(320));
            let h = (rc.bottom - rc.top).min((work.bottom - work.top).max(240));
            let x = rc.left.clamp(work.left, (work.right - w).max(work.left));
            let y = rc.top.clamp(work.top, (work.bottom - h).max(work.top));
            unsafe {
                SetWindowPos(
                    hwnd,
                    null_mut(),
                    x,
                    y,
                    w.max(1),
                    h.max(1),
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                // ⚠️ 不能指望 `SetWindowPos` 带出的 `WM_SIZE` 去重排：
                // 它是**同步**嵌在这里发出来的，而 `with_app` 重入闸门此刻正
                // 处于占用状态（我们就在闸门里面），那条 WM_SIZE 会被交回
                // `DefWindowProc` 直接丢掉 —— 症状是窗口放大了、控件还留在
                // 旧位置（100% → 200% 时挤在左上角八分之一里）。
                // 与 `create_children` 里「显式建子控件」是同一个原因。
                let mut cli: RECT = zeroed();
                if GetClientRect(hwnd, &mut cli) != 0 {
                    layout_children(&mut a.config, cli.right, cli.bottom);
                }
                // 分组标题 / 色块 / 预览区是父窗口自己画的，不重画会留在旧位置。
                InvalidateRect(hwnd, null(), 1);
            }
            0
        }

        // 静态文字控件自己的类刷子是 COLOR_BTNFACE：不管的话在白底窗口上会留下
        // 一个个灰方块。这里把底色和字色都交回给系统色 —— 于是标签看起来就是
        // 「直接印在窗口上」的。
        WM_CTLCOLORSTATIC => {
            let dc = wparam as HDC;
            SetBkColor(dc, GetSysColor(COLOR_WINDOW));
            SetTextColor(dc, GetSysColor(COLOR_WINDOWTEXT));
            a.config.bg_brush as LRESULT
        }

        WM_PAINT => {
            paint(a, hwnd);
            0
        }

        WM_MEASUREITEM => {
            let m = &mut *(lparam as *mut MEASUREITEMSTRUCT);
            if m.CtlType == ODT_LISTBOX && m.CtlID as i32 == ID_FONT_LIST {
                // 行高是物理像素，必须跟着 DPI 放大 —— 否则 200% 屏上是
                // 「字号 36px、行高 26px」，每行的字都压住下一行。
                m.itemHeight = a.config.sp(ITEM_H).max(1) as u32;
                return 1; // TRUE：已处理
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }

        WM_DRAWITEM => {
            draw_item(&a.config, lparam as *const DRAWITEMSTRUCT);
            1 // TRUE：已处理
        }

        WM_COMMAND => {
            let id = (wparam & 0xFFFF) as i32;
            let code = ((wparam >> 16) & 0xFFFF) as u32;
            if id == ID_FONT_LIST && code == LBN_SELCHANGE {
                let sel = SendMessageW(a.config.list, LB_GETCURSEL, 0, 0) as isize;
                if sel >= 0 {
                    if let Some(face) = a.config.items.get(sel as usize).cloned() {
                        a.set_font(&face);
                        a.config.rebuild_preview_font(&face);
                        // bErase=true：换字体后预览区必须连底一起重画（否则叠字）
                        InvalidateRect(hwnd, &a.config.preview_rc, 1);
                    }
                }
            } else if id == ID_BTN_PAGE && code == BN_CLICKED {
                a.config.page = a.config.page.other();
                // 两页高度不同，沿用上一页的滚动偏移会出现「切过去就在半截」。
                a.config.scroll = 0;
                apply_page(&mut a.config);
                let mut cli: RECT = zeroed();
                if GetClientRect(hwnd, &mut cli) != 0 {
                    layout_children(&mut a.config, cli.right, cli.bottom);
                }
                // 分组标题是自绘的（`paint` 里按当前页的槽位画），必须整窗重画
                InvalidateRect(hwnd, null(), 1);
            } else if id == ID_BTN_FONT_DEFAULT && code == BN_CLICKED {
                let face = FONT_PRESETS[0].to_string();
                a.set_font(&face);
                // 列表 + 预览 + 所有控件一起回到与 cfg 一致的状态
                sync_panel(a);
            } else if code == BN_CLICKED {
                on_setting_click(a, id);
            }
            0
        }

        WM_CLOSE => {
            trace("cfg", "WM_CLOSE");
            a.config.free_resources();
            DestroyWindow(hwnd);
            a.config.release_owned_after_destroy();
            0
        }

        WM_DESTROY => {
            trace(
                "cfg",
                &format!("WM_DESTROY hwnd={hwnd:?} 记录的={:?}", a.config.hwnd),
            );
            // ⚠️ 这里**不能** PostQuitMessage —— 这是设置面板，不是主窗口。
            // 正常关闭路径已在 WM_CLOSE / close() 里释放；这里兜底处理
            // 由父窗口销毁等外部路径，重复调用是幂等的。
            if a.config.hwnd == hwnd {
                a.config.free_resources();
                // 走到这里窗口已经在销毁中，被推迟的刷子/图标可以收了
                a.config.release_owned_after_destroy();
            }
            0
        }

        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

