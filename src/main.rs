// In release builds, no black console window behind the app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::time::Duration;

use anyhow::Result;
use slint::{ComponentHandle, ModelRc, VecModel};

use spotfox::config::{Config, paths};
use spotfox::controller::{self, Cmd, Controller, MEDIA};
use spotfox::{AppState, AppWindow, SceneClock, media, theme};

fn init_logging() {
    let mut builder = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn,spotfox=info"));
    if !cfg!(debug_assertions) {
        // The previous session's log is kept beside the new one: after a
        // problem, restarting must not erase what explains it.
        let log_file = paths().log_file();
        let _ = std::fs::rename(&log_file, log_file.with_extension("prev.log"));
        if let Ok(file) = std::fs::File::create(&log_file) {
            builder.target(env_logger::Target::Pipe(Box::new(file)));
        }
    }
    builder.init();

    // A release build has no console: a panic is written to the log, with
    // where it happened, instead of vanishing.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let backtrace = std::backtrace::Backtrace::force_capture();
        log::error!("panic: {info}\n{backtrace}");
        default_hook(info);
    }));
}

/// Tells the user that Spotfox stopped working and must be restarted.
fn fatal_message(text: &str) {
    #[cfg(target_os = "windows")]
    {
        let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
        let (body, title) = (wide(text), wide("Spotfox"));
        // MB_OK | MB_ICONERROR
        unsafe { win_fix::MessageBoxW(std::ptr::null_mut(), body.as_ptr(), title.as_ptr(), 0x10) };
    }
    #[cfg(not(target_os = "windows"))]
    eprintln!("{text}");
}

/// One Spotfox at a time: a second launch brings the open window to the front
/// and quits (two copies would share the same files and Connect device).
#[cfg(target_os = "windows")]
fn already_running() -> bool {
    let name: Vec<u16> = "Local\\Spotfox.SingleInstance"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    // The mutex lives as long as the process; it is never closed on purpose.
    let handle = unsafe { win_fix::CreateMutexW(std::ptr::null_mut(), 0, name.as_ptr()) };
    const ERROR_ALREADY_EXISTS: u32 = 183;
    if handle.is_null() || unsafe { win_fix::GetLastError() } != ERROR_ALREADY_EXISTS {
        return false;
    }
    let title: Vec<u16> = "Spotfox".encode_utf16().chain(std::iter::once(0)).collect();
    let hwnd = unsafe { win_fix::FindWindowW(std::ptr::null(), title.as_ptr()) };
    if !hwnd.is_null() {
        const SW_RESTORE: i32 = 9;
        unsafe {
            win_fix::ShowWindow(hwnd, SW_RESTORE);
            win_fix::SetForegroundWindow(hwnd);
        }
    }
    true
}

/// macOS and Linux: a lock on a file in the user's temporary folder, held
/// until the process ends. (On macOS, Finder already refuses to open the app
/// twice; this covers launches from a terminal.)
#[cfg(not(target_os = "windows"))]
fn already_running() -> bool {
    let user = std::env::var("USER").unwrap_or_default();
    let path = std::env::temp_dir().join(format!("spotfox-{user}.lock"));
    let Ok(file) = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(&path)
    else {
        return false;
    };
    match file.try_lock() {
        Ok(()) => {
            // Released by the system when the process ends.
            std::mem::forget(file);
            false
        }
        Err(std::fs::TryLockError::WouldBlock) => {
            eprintln!("Spotfox is already running.");
            true
        }
        Err(_) => false,
    }
}

/// The platform name the interface adapts to (window buttons, shortcuts).
fn platform_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else {
        "linux"
    }
}

fn window_hwnd(app: &AppWindow) -> Option<*mut std::ffi::c_void> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = app.window().window_handle();
    let wh = handle.window_handle().ok()?;
    match wh.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get() as *mut std::ffi::c_void),
        _ => None,
    }
}

/// macOS: the window keeps its native frame, made transparent so the app's
/// colors reach the top edge, and the traffic lights are moved down to sit
/// in the middle of the app's 52 px toolbar strip.
#[cfg(target_os = "macos")]
mod mac_window {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSView, NSWindowButton};
    use objc2_foundation::NSPoint;

    /// Height of the strip the traffic lights are centered in (the toolbar).
    const STRIP: f64 = 52.0;
    /// Left edge of the first light.
    const LEFT: f64 = 20.0;

    pub fn ns_view(app: &crate::AppWindow) -> Option<*mut std::ffi::c_void> {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use slint::ComponentHandle;
        let handle = app.window().window_handle();
        let wh = handle.window_handle().ok()?;
        match wh.as_raw() {
            RawWindowHandle::AppKit(h) => Some(h.ns_view.as_ptr()),
            _ => None,
        }
    }

    /// Places the traffic lights. macOS puts them back on every resize and
    /// full-screen change, so this runs again each time the size changes.
    pub fn place_traffic_lights(ns_view: *mut std::ffi::c_void) {
        if MainThreadMarker::new().is_none() || ns_view.is_null() {
            return;
        }
        // SAFETY: winit's content view, alive as long as the window, and
        // only touched on the main thread.
        let view: &NSView = unsafe { &*ns_view.cast::<NSView>() };
        let Some(window) = view.window() else { return };
        let buttons = [
            window.standardWindowButton(NSWindowButton::CloseButton),
            window.standardWindowButton(NSWindowButton::MiniaturizeButton),
            window.standardWindowButton(NSWindowButton::ZoomButton),
        ];
        let [Some(close), Some(minimize), Some(zoom)] = buttons else { return };
        // The buttons' parent is the title bar; its parent, the container
        // that sets the title bar's height.
        let Some(container) = (unsafe { close.superview().and_then(|bar| bar.superview()) }) else {
            return;
        };
        let mut frame = container.frame();
        frame.size.height = STRIP;
        frame.origin.y = window.frame().size.height - STRIP;
        container.setFrame(frame);
        let spacing = minimize.frame().origin.x - close.frame().origin.x;
        for (i, button) in [close, minimize, zoom].iter().enumerate() {
            let size = button.frame().size;
            button.setFrameOrigin(NSPoint::new(LEFT + i as f64 * spacing, (STRIP - size.height) / 2.0));
        }
    }
}

/// Win32 calls for the frameless window: single instance, rounded corners, and
/// restoring a movable/resizable state after maximize/restore (winit can keep a
/// capture or drag stuck).
#[cfg(target_os = "windows")]
mod win_fix {
    use std::ffi::c_void;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub fn CreateMutexW(attributes: *mut c_void, initial_owner: i32, name: *const u16) -> *mut c_void;
        pub fn GetLastError() -> u32;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        pub fn MessageBoxW(hwnd: *mut c_void, text: *const u16, caption: *const u16, kind: u32) -> i32;
        pub fn FindWindowW(class: *const u16, title: *const u16) -> *mut c_void;
        pub fn ShowWindow(hwnd: *mut c_void, cmd: i32) -> i32;
        pub fn SetForegroundWindow(hwnd: *mut c_void) -> i32;
        fn IsWindow(hwnd: *mut c_void) -> i32;
        fn IsZoomed(hwnd: *mut c_void) -> i32;
        fn GetWindowRect(hwnd: *mut c_void, rect: *mut Rect) -> i32;
        fn MonitorFromWindow(hwnd: *mut c_void, flags: u32) -> *mut c_void;
        fn GetMonitorInfoW(monitor: *mut c_void, info: *mut MonitorInfo) -> i32;
        fn GetDpiForWindow(hwnd: *mut c_void) -> u32;
        fn ReleaseCapture() -> i32;
        fn PostMessageW(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> i32;
        fn GetWindowLongPtrW(hwnd: *mut c_void, index: i32) -> isize;
        fn SetWindowLongPtrW(hwnd: *mut c_void, index: i32, value: isize) -> isize;
        fn SetWindowPos(hwnd: *mut c_void, after: *mut c_void, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> i32;
    }

    #[link(name = "dwmapi")]
    unsafe extern "system" {
        fn DwmSetWindowAttribute(hwnd: *mut c_void, attr: u32, value: *const c_void, size: u32) -> i32;
    }

    const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
    const DWMWA_BORDER_COLOR: u32 = 34;
    const DWMWCP_ROUND: u32 = 2;
    const DWMWA_COLOR_NONE: u32 = 0xFFFF_FFFE;

    /// Windows 11: rounded corners for the frameless window. The UI draws its
    /// own border, so DWM's is removed. No effect on Windows 10 (the
    /// attributes are unknown there and the call fails).
    pub fn round_corners(hwnd: *mut c_void) {
        for (attr, value) in [
            (DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND),
            (DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE),
        ] {
            unsafe {
                DwmSetWindowAttribute(hwnd, attr, &value as *const u32 as *const c_void, 4);
            }
        }
    }

    const GWL_STYLE: i32 = -16;
    const WM_EXITSIZEMOVE: u32 = 0x0232;
    const WS_THICKFRAME: u32 = 0x0004_0000;
    const WS_MAXIMIZEBOX: u32 = 0x0001_0000;
    const WS_MINIMIZEBOX: u32 = 0x0002_0000;
    const SWP_NOSIZE: u32 = 0x0001;
    const SWP_NOMOVE: u32 = 0x0002;
    const SWP_NOZORDER: u32 = 0x0004;
    const SWP_NOACTIVATE: u32 = 0x0010;
    const SWP_FRAMECHANGED: u32 = 0x0020;

    pub fn reset_after_state_change(hwnd: *mut c_void) {
        unsafe {
            ReleaseCapture();
            // Forces winit out of its "drag in progress" state (otherwise
            // drag_window and drag_resize_window are ignored).
            PostMessageW(hwnd, WM_EXITSIZEMOVE, 0, 0);
            let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
            let wanted = WS_THICKFRAME | WS_MAXIMIZEBOX | WS_MINIMIZEBOX;
            if style & wanted != wanted {
                SetWindowLongPtrW(hwnd, GWL_STYLE, (style | wanted) as isize);
                SetWindowPos(
                    hwnd,
                    std::ptr::null_mut(),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                );
            }
        }
    }

    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    pub struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    #[repr(C)]
    pub struct MonitorInfo {
        size: u32,
        monitor: Rect,
        work: Rect,
        flags: u32,
    }

    /// Maximized window: how far it extends past the screen's work area, in
    /// logical pixels (a maximized window with a resize border overflows by
    /// that border's thickness). 0 if it doesn't overflow.
    fn bleed(hwnd: *mut c_void) -> f32 {
        const MONITOR_DEFAULTTONEAREST: u32 = 2;
        unsafe {
            if IsZoomed(hwnd) == 0 {
                return 0.0;
            }
            let mut win = Rect::default();
            let mut info = MonitorInfo {
                size: std::mem::size_of::<MonitorInfo>() as u32,
                monitor: Rect::default(),
                work: Rect::default(),
                flags: 0,
            };
            if GetWindowRect(hwnd, &mut win) == 0
                || GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut info) == 0
            {
                return 0.0;
            }
            let over = (win.right - info.work.right)
                .min(info.work.left - win.left)
                .clamp(0, 32);
            let dpi = GetDpiForWindow(hwnd).max(96);
            over as f32 * 96.0 / dpi as f32
        }
    }

    pub fn watch(hwnd: *mut c_void, on_bleed: impl Fn(f32) + Send + 'static) {
        let addr = hwnd as usize;
        std::thread::spawn(move || {
            let hwnd = addr as *mut c_void;
            let mut was_maximized = unsafe { IsZoomed(hwnd) != 0 };
            on_bleed(bleed(hwnd));
            loop {
                std::thread::sleep(std::time::Duration::from_millis(120));
                if unsafe { IsWindow(hwnd) } == 0 {
                    break;
                }
                let maximized = unsafe { IsZoomed(hwnd) != 0 };
                if maximized != was_maximized {
                    reset_after_state_change(hwnd);
                    was_maximized = maximized;
                    // Let Windows finish placing the window before measuring.
                    std::thread::sleep(std::time::Duration::from_millis(60));
                    on_bleed(bleed(hwnd));
                }
            }
        });
    }
}

/// macOS: a native window with a see-through title bar, the content running
/// underneath it (see `mac_window`).
#[cfg(target_os = "macos")]
fn select_backend() {
    use slint::winit_030::winit::platform::macos::WindowAttributesExtMacOS;
    let selected = slint::BackendSelector::new()
        .with_winit_window_attributes_hook(|attributes| {
            attributes
                .with_titlebar_transparent(true)
                .with_title_hidden(true)
                .with_fullsize_content_view(true)
        })
        .select();
    if let Err(e) = selected {
        log::warn!("window backend: {e}");
    }
}

#[cfg(not(target_os = "macos"))]
fn select_backend() {}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let selftest = args.get(1).map(String::as_str) == Some("--net-selftest");
    // Checked before anything touches a file: a second launch must leave the
    // open window's log and settings alone.
    if !selftest && already_running() {
        return Ok(());
    }
    // Before any window: the taskbar groups it with the shortcuts' identity.
    spotfox::shortcuts::set_process_identity();
    init_logging();
    log::info!("starting Spotfox {}", env!("CARGO_PKG_VERSION"));

    let config = Config::load();
    spotfox::net::connect::set_device_name(&config.device_name);
    let themes = theme::load_all();

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;

    // Headless network diagnostics: `spotfox --net-selftest [query]`.
    if selftest {
        return runtime.block_on(spotfox::net::selftest::run(args.get(2).cloned()));
    }

    select_backend();
    let app = AppWindow::new()?;
    let state = app.global::<AppState>();
    state.set_platform(platform_name().into());

    let current = themes.iter().find(|t| t.name == config.theme).unwrap_or(&themes[0]);
    theme::apply(&app, current, None, false);

    // Animated themes use wall-clock time so a busy UI does not slow them down.
    let launched = std::time::Instant::now();
    app.global::<SceneClock>()
        .on_wall(move || launched.elapsed().as_millis() as i64);
    state.set_themes(ModelRc::new(VecModel::from(
        themes.iter().map(theme::info).collect::<Vec<_>>(),
    )));
    state.set_current_theme(current.name.clone().into());
    state.set_dynamic_accent(config.dynamic_accent);
    state.set_bitrate(config.bitrate as i32);
    state.set_audio_quality(config.audio_quality as i32);
    state.set_compact_rows(config.compact_rows);
    state.set_np_speed(config.playback_speed);
    state.set_np_keep_pitch(config.keep_pitch);
    state.set_normalization(config.normalization);
    state.set_eq_enabled(config.eq_enabled);
    state.set_eq_preamp(config.eq_preamp);
    state.set_eq_preset(config.eq_preset.clone().into());
    state.set_eq_preset_label(spotfox::equalizer::preset_label(&config.eq_preset).into());
    state.set_eq_band_0(config.eq_bands.first().copied().unwrap_or(0.0));
    state.set_eq_band_1(config.eq_bands.get(1).copied().unwrap_or(0.0));
    state.set_eq_band_2(config.eq_bands.get(2).copied().unwrap_or(0.0));
    state.set_eq_band_3(config.eq_bands.get(3).copied().unwrap_or(0.0));
    state.set_eq_band_4(config.eq_bands.get(4).copied().unwrap_or(0.0));
    state.set_eq_band_5(config.eq_bands.get(5).copied().unwrap_or(0.0));
    state.set_np_volume(config.volume);
    // The displayed position comes from the audio; the UI must not run its own clock.
    state.set_np_clocked(true);
    state.set_device_name(config.device_name.clone().into());
    state.set_version(env!("CARGO_PKG_VERSION").into());
    {
        use spotfox::shortcuts::{self, Location};
        state.set_shortcuts_supported(shortcuts::supported());
        state.set_shortcut_menu_name(shortcuts::menu_name().into());
        let current = shortcuts::status();
        state.set_shortcut_menu(current.menu);
        state.set_shortcut_desktop(current.desktop);
        state.set_shortcuts_location(
            match shortcuts::location() {
                Location::Temporary => "temporary",
                Location::Downloads => "downloads",
                Location::Fine => "",
            }
            .into(),
        );
        // Spotfox was moved since its shortcuts were made: they follow it.
        if shortcuts::supported() && (current.menu || current.desktop) {
            std::thread::spawn(shortcuts::follow_moves);
        }
    }
    state.on_format_time(|ms| controller::format_time(ms.max(0) as u32).into());

    let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<Cmd>();

    macro_rules! wire {
        // `||` is one token: a callback without arguments has its own rule.
        ($method:ident, || $cmd:expr) => {{
            let tx = tx.clone();
            state.$method(move || {
                let _ = tx.send($cmd);
            });
        }};
        ($method:ident, |$($arg:ident),*| $cmd:expr) => {{
            let tx = tx.clone();
            state.$method(move |$($arg),*| {
                let _ = tx.send($cmd);
            });
        }};
    }

    wire!(on_login, || Cmd::Login);
    state.on_open_url(|url| {
        let url = url.to_string();
        if url.starts_with("https://") {
            if let Err(e) = open::that_detached(&url) {
                log::warn!("opening {url}: {e}");
            }
        }
    });
    {
        let weak = app.as_weak();
        state.on_notify(move |text| {
            if let Some(app) = weak.upgrade() {
                controller::show_toast(&app, &text);
            }
        });
    }
    wire!(on_logout, || Cmd::Logout);
    wire!(on_pick_profile_picture, || Cmd::PickProfilePicture);
    wire!(on_save_profile, |name, picture| Cmd::SaveProfile(
        name.to_string(),
        picture.to_string()
    ));
    {
        // The page being left says how far it is scrolled: "back" returns there.
        let tx = tx.clone();
        let weak = app.as_weak();
        state.on_navigate(move |kind, id| {
            let scroll = weak
                .upgrade()
                .map(|app| app.global::<AppState>().get_page_scroll())
                .unwrap_or(0.0);
            let _ = tx.send(Cmd::Navigate(kind.to_string(), id.to_string(), scroll));
        });
    }
    wire!(on_go_back, || Cmd::Back);
    wire!(on_search, |q| Cmd::Search(q.to_string()));
    wire!(on_commit_search, |q| Cmd::CommitSearch(q.to_string()));
    wire!(on_search_more, || Cmd::SearchMore);
    wire!(on_remove_recent_search, |q| Cmd::RemoveRecentSearch(q.to_string()));
    wire!(on_clear_recent_searches, || Cmd::ClearRecentSearches);
    wire!(on_play_in_list, |list, index| Cmd::PlayInList(
        list.to_string(),
        index.max(0) as usize
    ));
    wire!(on_play_item, |uri| Cmd::PlayItem(uri.to_string()));
    wire!(on_toggle_play, || Cmd::TogglePlay);
    wire!(on_next, || Cmd::Next);
    wire!(on_prev, || Cmd::Prev);
    wire!(on_seek, |ms| Cmd::Seek(ms.max(0) as u32));
    wire!(on_seek_lyric, |ms| Cmd::SeekLyric(ms.max(0) as u32));
    wire!(on_set_volume, |v| Cmd::SetVolume(v));
    wire!(on_toggle_shuffle, || Cmd::ToggleShuffle);
    wire!(on_cycle_repeat, || Cmd::CycleRepeat);
    wire!(on_toggle_like, || Cmd::ToggleLike);
    wire!(on_like_uri, |uri| Cmd::LikeUri(uri.to_string()));
    wire!(on_queue_uri, |uri| Cmd::QueueUri(uri.to_string()));
    wire!(on_copy_link, |uri| Cmd::CopyLink(uri.to_string()));
    wire!(on_save_track, |uri, name| Cmd::SaveTrack(
        uri.to_string(),
        name.to_string()
    ));
    wire!(on_toggle_coll_saved, || Cmd::ToggleCollSaved);
    wire!(on_toggle_follow_artist, || Cmd::ToggleFollowArtist);
    wire!(on_create_playlist, |name, description, uri| Cmd::CreatePlaylist(
        name.to_string(),
        description.to_string(),
        uri.to_string()
    ));
    wire!(on_save_playlist_details, |id, name, description| {
        Cmd::SavePlaylistDetails(id.to_string(), name.to_string(), description.to_string())
    });
    wire!(on_delete_playlist, |id| Cmd::DeletePlaylist(id.to_string()));
    wire!(on_remove_playlist, |id| Cmd::RemovePlaylist(id.to_string()));
    wire!(on_add_to_playlist, |uri, id| Cmd::AddToPlaylist(
        uri.to_string(),
        id.to_string()
    ));
    wire!(on_remove_from_playlist, |uri| Cmd::RemoveFromPlaylist(uri.to_string()));
    wire!(on_sort_collection, |key| Cmd::SortCollection(key.to_string()));
    wire!(on_set_theme, |name| Cmd::SetTheme(name.to_string()));
    wire!(on_set_dynamic_accent, |on| Cmd::SetDynamicAccent(on));
    wire!(on_set_bitrate, |b| Cmd::SetBitrate(b.clamp(96, 320) as u16));
    wire!(on_set_audio_quality, |q| Cmd::SetAudioQuality(
        q.clamp(0, spotfox::stream::LOSSLESS_KBPS as i32) as u16
    ));
    wire!(on_set_normalization, |on| Cmd::SetNormalization(on));
    wire!(on_set_eq_enabled, |on| Cmd::SetEqEnabled(on));
    wire!(on_set_eq_preamp, |v| Cmd::SetEqPreamp(v));
    wire!(on_set_eq_band, |i, v| Cmd::SetEqBand(i, v));
    wire!(on_set_eq_preset, |id| Cmd::SetEqPreset(id.to_string()));
    wire!(on_reset_eq, || Cmd::ResetEq);
    wire!(on_filter_collection, |q| Cmd::FilterCollection(q.to_string()));
    wire!(on_set_compact_rows, |on| Cmd::SetCompactRows(on));
    wire!(on_set_speed, |v| Cmd::SetSpeed(v));
    wire!(on_set_keep_pitch, |on| Cmd::SetKeepPitch(on));
    wire!(on_retry, || Cmd::Retry);

    wire!(on_set_library_filter, |f| Cmd::SetLibraryFilter(f.to_string()));
    wire!(on_open_themes_folder, || Cmd::OpenThemesFolder);
    wire!(on_set_shortcuts, |menu, desktop, from_offer| Cmd::SetShortcuts(menu, desktop, from_offer));
    wire!(on_dismiss_shortcuts, || Cmd::DismissShortcuts);

    // macOS: the traffic lights go back to their place after every resize.
    #[cfg(target_os = "macos")]
    {
        let weak = app.as_weak();
        app.on_geometry_changed(move || {
            if let Some(view) = weak.upgrade().and_then(|app| mac_window::ns_view(&app)) {
                mac_window::place_traffic_lights(view);
            }
        });
    }

    // Native window setup and system media controls need the window to exist.
    {
        let weak = app.as_weak();
        let tx = tx.clone();
        slint::Timer::single_shot(Duration::from_millis(300), move || {
            let Some(app) = weak.upgrade() else { return };
            let hwnd = window_hwnd(&app);
            #[cfg(target_os = "windows")]
            if let Some(h) = hwnd {
                win_fix::round_corners(h);
                let weak = app.as_weak();
                win_fix::watch(h, move |px| {
                    log::info!("window bleed when maximized: {px} px");
                    let _ = weak.upgrade_in_event_loop(move |app| app.global::<AppState>().set_window_bleed(px));
                });
            }
            #[cfg(target_os = "macos")]
            if let Some(view) = mac_window::ns_view(&app) {
                mac_window::place_traffic_lights(view);
            }
            let media = media::Media::new(hwnd, move |ev| {
                let _ = tx.send(Cmd::Media(ev));
            });
            MEDIA.with(|m| *m.borrow_mut() = Some(media));
        });
    }

    let controller = Controller::new(app.as_weak(), tx.clone(), config, themes);
    let controller_task = runtime.spawn(controller.run(rx));
    // A panicked controller leaves a window that ignores every click: tell the user.
    runtime.spawn(async move {
        if let Err(e) = controller_task.await {
            if e.is_panic() {
                log::error!("the controller stopped after a panic");
                let _ = tokio::task::spawn_blocking(|| {
                    fatal_message("Spotfox ran into a problem and has to be restarted.\n\nDetails are in the log file.")
                })
                .await;
            }
        }
    });

    app.run()?;

    // Clean shutdown: release the Connect device and save the config.
    let (ack_tx, ack_rx) = tokio::sync::oneshot::channel();
    if tx.send(Cmd::Shutdown(ack_tx)).is_ok() {
        let _ = runtime.block_on(async { tokio::time::timeout(Duration::from_secs(2), ack_rx).await });
    }
    MEDIA.with(|m| m.borrow_mut().take());
    runtime.shutdown_timeout(Duration::from_secs(1));
    Ok(())
}
