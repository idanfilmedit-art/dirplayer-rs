//! Movie-in-a-Window (MIAW) support (`window(name)`, `open`, `moveToFront`,
//! `forget`, `close`, and `tell the stage` / `tell window(...)`).
//!
//! Built on top of the engine's existing `NESTED_PLAYERS` multi-player
//! infrastructure, with Director-accurate shared global variable sync between
//! host Stage (`ACTIVE_PLAYER_ID == 0`) and open MIAW sub-players (`id > 0`).

use crate::{
    director::{
        file::read_director_file_bytes,
        lingo::datum::Datum,
    },
    player::{
        bitmap::bitmap::{Bitmap, BuiltInPalette, PaletteRef},
        geometry::IntRect,
        marshal_datum,
        player_mut,
        reserve_player_mut,
        reserve_player_mut_async,
        reserve_player_ref,
        symbols::{builtin::BuiltInSymbol, symbol::Symbol},
        with_active_player,
        DatumRef, DirPlayer, PlayerVMCommand, ScriptError,
        ACTIVE_PLAYER_ID, NESTED_EVENT_TX, NESTED_PLAYERS, NESTED_PLAYER_KEYS, PLAYER_OPT,
    },
};
use log::{debug, warn};

#[derive(Clone, Debug)]
pub struct MiawWindow {
    pub name: String,
    pub file_name: String,
    pub rect: IntRect,
    pub window_type: i32,
    pub title_visible: bool,
    pub visible: bool,
    pub player_id: Option<usize>,
    pub open: bool,
}

pub static mut MIAW_WINDOWS: Vec<MiawWindow> = Vec::new();
pub static mut PENDING_FORGET_IDS: Vec<(usize, u32)> = Vec::new();
pub static mut EXITED_PLAYER_IDS: Vec<usize> = Vec::new();

pub fn mark_player_exited(id: usize) {
    unsafe {
        if !EXITED_PLAYER_IDS.contains(&id) {
            EXITED_PLAYER_IDS.push(id);
        }
    }
}

fn find_window_idx(name: &str) -> Option<usize> {
    unsafe {
        MIAW_WINDOWS
            .iter()
            .position(|w| w.name.eq_ignore_ascii_case(name))
    }
}

pub fn window_exists(name: &str) -> bool {
    find_window_idx(name).is_some()
}

pub fn window_player_id(name: &str) -> Option<usize> {
    unsafe {
        find_window_idx(name).and_then(|i| MIAW_WINDOWS[i].player_id)
    }
}

pub fn open_window_names() -> Vec<String> {
    unsafe {
        MIAW_WINDOWS
            .iter()
            .filter(|w| w.open)
            .map(|w| w.name.clone())
            .collect()
    }
}

pub fn has_open_windows() -> bool {
    unsafe { MIAW_WINDOWS.iter().any(|w| w.open && w.visible && w.player_id.is_some()) }
}

pub fn get_or_create_window(name: &str) -> String {
    unsafe {
        if let Some(i) = find_window_idx(name) {
            return MIAW_WINDOWS[i].name.clone();
        }
        let win = MiawWindow {
            name: name.to_string(),
            file_name: name.to_string(),
            rect: IntRect::from(0, 0, 640, 480),
            window_type: 0,
            title_visible: true,
            visible: false,
            player_id: None,
            open: false,
        };
        MIAW_WINDOWS.push(win);
        name.to_string()
    }
}

pub fn move_to_front(name: &str) {
    unsafe {
        if let Some(idx) = find_window_idx(name) {
            let win = MIAW_WINDOWS.remove(idx);
            MIAW_WINDOWS.push(win);
        }
    }
}

pub fn get_window_prop(
    player: &mut DirPlayer,
    name: &str,
    prop_name: Symbol,
) -> Result<Datum, ScriptError> {
    let win = unsafe {
        find_window_idx(name)
            .map(|i| MIAW_WINDOWS[i].clone())
            .unwrap_or(MiawWindow {
                name: name.to_string(),
                file_name: String::new(),
                rect: IntRect::from(0, 0, 640, 480),
                window_type: 0,
                title_visible: true,
                visible: false,
                player_id: None,
                open: false,
            })
    };
    let _ = player;
    match prop_name.into_builtin() {
        Some(BuiltInSymbol::Rect) => Ok(Datum::Rect(
            [
                win.rect.left as f64,
                win.rect.top as f64,
                win.rect.right as f64,
                win.rect.bottom as f64,
            ],
            0,
        )),
        Some(BuiltInSymbol::FileName) => Ok(Datum::String(win.file_name)),
        Some(BuiltInSymbol::WindowType) => Ok(Datum::Int(win.window_type)),
        Some(BuiltInSymbol::TitleVisible) => Ok(Datum::Int(if win.title_visible { 1 } else { 0 })),
        Some(BuiltInSymbol::Visible) => Ok(Datum::Int(if win.visible { 1 } else { 0 })),
        Some(BuiltInSymbol::Name) | Some(BuiltInSymbol::Title) => Ok(Datum::String(win.name)),
        _ => Ok(Datum::Void),
    }
}

pub fn set_window_prop(
    name: &str,
    prop_name: Symbol,
    value: Datum,
) -> Result<(), ScriptError> {
    let _ = get_or_create_window(name);
    unsafe {
        let Some(idx) = find_window_idx(name) else {
            return Ok(());
        };
        let win = &mut MIAW_WINDOWS[idx];
        match prop_name.into_builtin() {
            Some(BuiltInSymbol::Rect) => {
                if let Datum::Rect(r, _) = value {
                    win.rect = IntRect::from(r[0] as i32, r[1] as i32, r[2] as i32, r[3] as i32);
                }
            }
            Some(BuiltInSymbol::FileName) => {
                win.file_name = value.string_value().unwrap_or_default();
            }
            Some(BuiltInSymbol::WindowType) => {
                win.window_type = value.int_value().unwrap_or(0);
            }
            Some(BuiltInSymbol::TitleVisible) => {
                win.title_visible = value.to_bool().unwrap_or(true);
            }
            Some(BuiltInSymbol::Visible) => {
                win.visible = value.to_bool().unwrap_or(true);
            }
            Some(BuiltInSymbol::Title) | Some(BuiltInSymbol::Name) => {}
            _ => {}
        }
    }
    Ok(())
}

/// Normalize a Director Windows/Mac/relative path (`C:\Science\bonus\bonus`,
/// `@\\foo\\bar`, `mini.psd`, etc.) into a browser-fetchable URL string.
pub fn normalize_director_url(
    player: &DirPlayer,
    raw: &str,
    default_ext: Option<&str>,
) -> String {
    let trimmed = raw.trim();
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") || trimmed.starts_with('/') {
        let mut s = trimmed.to_string();
        if let Some(ext) = default_ext {
            let last_seg = s.rsplit('/').next().unwrap_or(&s);
            if !last_seg.contains('.') {
                s = format!("{}.{}", s, ext);
            }
        }
        return s;
    }

    let mut path = trimmed.replace('\\', "/");
    let is_windows_absolute = path.len() >= 3
        && path.as_bytes()[1] == b':'
        && path.as_bytes()[2] == b'/'
        && path.as_bytes()[0].is_ascii_alphabetic();

    if is_windows_absolute {
        let override_base = web_sys::window()
            .and_then(|window| {
                js_sys::Reflect::get(
                    &window,
                    &wasm_bindgen::JsValue::from_str("__DIRPLAYER_MOVIE_PATH_OVERRIDE__"),
                )
                .ok()
            })
            .and_then(|value| value.as_string())
            .or_else(|| player.net_manager.override_base_path.clone())
            .map(|p| p.replace('\\', "/").trim_end_matches('/').to_string());

        let abs_lower = path.to_ascii_lowercase();
        let rel = override_base
            .as_deref()
            .and_then(|base| {
                let base_lower = base.to_ascii_lowercase();
                abs_lower
                    .strip_prefix(&base_lower)
                    .filter(|_| {
                        path.len() == base.len() || path.as_bytes().get(base.len()) == Some(&b'/')
                    })
                    .map(|_| path[base.len()..].trim_start_matches('/'))
            })
            .unwrap_or_else(|| {
                let drive_rel = path.get(3..).unwrap_or("");
                if drive_rel.len() >= 8 && drive_rel[..8].eq_ignore_ascii_case("science/") {
                    &drive_rel[8..]
                } else if drive_rel.len() >= 11 && drive_rel[..11].eq_ignore_ascii_case("scienceheb/") {
                    &drive_rel[11..]
                } else {
                    drive_rel
                }
            });
        let rel = rel.trim_matches('/').to_string();
        path = player
            .net_manager
            .base_path
            .as_ref()
            .and_then(|base| base.join("/").ok())
            .and_then(|root| root.join(&rel).ok())
            .map(|u| u.to_string())
            .unwrap_or_else(|| format!("/{}", rel));
    } else if path.starts_with("@//") {
        path = format!("../{}", &path[3..]);
    } else if path.starts_with("@/") {
        path = format!("./{}", &path[2..]);
    } else if path.starts_with('@') {
        path = path[1..].to_string();
    }

    if let Some(ext) = default_ext {
        let last_seg = path.rsplit('/').next().unwrap_or(&path);
        if !last_seg.contains('.') {
            path = format!("{}.{}", path, ext);
        }
    }

    if !path.starts_with("http://") && !path.starts_with("https://") && !path.starts_with('/') {
        if let Some(base) = player.net_manager.base_path.as_ref() {
            if let Ok(joined) = base.join(&path) {
                return joined.to_string();
            }
        }
    }
    path
}

fn is_marshalable(from: &DirPlayer, r: &DatumRef, depth: u8) -> bool {
    if depth > 12 {
        return false;
    }
    match from.get_datum(r) {
        Datum::Int(_)
        | Datum::Float(_)
        | Datum::String(_)
        | Datum::Symbol(_)
        | Datum::Void
        | Datum::Null
        | Datum::Rect(..)
        | Datum::Point(..)
        | Datum::ColorRef(_)
        | Datum::Stage
        | Datum::Window(_)
        | Datum::Vector(_) => true,
        Datum::List(_, items, _) => items.iter().all(|i| is_marshalable(from, i, depth + 1)),
        Datum::PropList(pairs, _) => pairs
            .iter()
            .all(|(k, v)| is_marshalable(from, k, depth + 1) && is_marshalable(from, v, depth + 1)),
        _ => false,
    }
}

/// Sync all marshalable Lingo global variables between two players (`0` = host
/// Stage, `N > 0` = `NESTED_PLAYERS[N - 1]`).
///
/// CRITICAL: `DatumRef::drop` decrements the refcount and deallocates the arena
/// slot in whichever player `ACTIVE_PLAYER_ID` currently points to. Therefore:
/// - replacing an existing entry in `to.globals` MUST drop the old `DatumRef`
///   with `ACTIVE_PLAYER_ID = to_id`;
/// - dropping the cloned source `keys` MUST run with `ACTIVE_PLAYER_ID = from_id`.
pub fn sync_globals(from_id: usize, to_id: usize) {
    if from_id == to_id {
        return;
    }
    unsafe {
        let saved_active = ACTIVE_PLAYER_ID;
        let from_ptr: *const DirPlayer = if from_id == 0 {
            match PLAYER_OPT.as_ref() {
                Some(p) => p as *const DirPlayer,
                None => return,
            }
        } else {
            match NESTED_PLAYERS.get(from_id - 1).and_then(|o| o.as_ref()) {
                Some(p) => p as *const DirPlayer,
                None => return,
            }
        };
        let to_ptr: *mut DirPlayer = if to_id == 0 {
            match PLAYER_OPT.as_mut() {
                Some(p) => p as *mut DirPlayer,
                None => return,
            }
        } else {
            match NESTED_PLAYERS.get_mut(to_id - 1).and_then(|o| o.as_mut()) {
                Some(p) => p as *mut DirPlayer,
                None => return,
            }
        };
        let from = &*from_ptr;
        let to = &mut *to_ptr;
        let keys: Vec<(Symbol, DatumRef)> = from
            .globals
            .iter()
            .map(|(k, v)| (*k, v.clone()))
            .collect();
        for (sym, val_ref) in &keys {
            if is_marshalable(from, val_ref, 0) {
                ACTIVE_PLAYER_ID = to_id;
                let marshaled = marshal_datum(from, to, val_ref);
                let old_ref = to.globals.insert(*sym, marshaled);
                drop(old_ref);
            }
        }
        ACTIVE_PLAYER_ID = from_id;
        drop(keys);
        ACTIVE_PLAYER_ID = saved_active;
    }
}

/// Open a MIAW window by name: fetch its Director movie, spawn a nested
/// `DirPlayer`, sync shared globals, load & start playback.
pub async fn open_window(name: &str) -> Result<(), ScriptError> {
    let _ = get_or_create_window(name);
    let (file_name, existing_id) = unsafe {
        let idx = find_window_idx(name).unwrap();
        let win = &mut MIAW_WINDOWS[idx];
        win.visible = true;
        if win.open && win.player_id.is_some() {
            (win.file_name.clone(), win.player_id)
        } else {
            (win.file_name.clone(), None)
        }
    };
    if let Some(id) = existing_id {
        move_to_front(name);
        sync_globals(0, id);
        return Ok(());
    }

    // Fetch movie bytes via host (player 0) net_manager
    let (task_id, movie_url, host_system_font) = unsafe {
        let host = match PLAYER_OPT.as_mut() {
            Some(p) => p,
            None => return Ok(()),
        };
        let ext = host.movie.file_name.split('.').last().unwrap_or("dxr");
        let url = normalize_director_url(host, &file_name, Some(ext));
        let prev = ACTIVE_PLAYER_ID;
        ACTIVE_PLAYER_ID = 0;
        let tid = host.net_manager.preload_net_thing(url.clone());
        ACTIVE_PLAYER_ID = prev;
        (
            tid,
            url,
            host.font_manager.system_font.clone(),
        )
    };

    warn!("[MIAW] open('{}') fetching '{}' (task {})", name, movie_url, task_id);

    // Poll until fetch completes
    let mut waited_ms: u64 = 0;
    const POLL_MS: u64 = 20;
    const TIMEOUT_MS: u64 = 30_000;
    let bytes_opt: Option<Vec<u8>> = loop {
        let res = unsafe {
            PLAYER_OPT
                .as_ref()
                .and_then(|host| host.net_manager.try_get_task_state(task_id))
                .and_then(|s| s.result.clone())
        };
        if let Some(r) = res {
            break r.ok();
        }
        if waited_ms >= TIMEOUT_MS {
            break None;
        }
        let _ = async_std::future::timeout(
            std::time::Duration::from_millis(POLL_MS),
            std::future::pending::<()>(),
        )
        .await;
        waited_ms += POLL_MS;
    };

    let Some(bytes) = bytes_opt else {
        warn!("[MIAW] failed to fetch '{}'", movie_url);
        return Ok(());
    };

    let base_url = url::Url::parse(&movie_url)
        .ok()
        .and_then(|u| u.join("./").ok())
        .or_else(|| unsafe { PLAYER_OPT.as_ref().and_then(|h| h.net_manager.base_path.clone()) })
        .unwrap_or_else(|| url::Url::parse("http://127.0.0.1/").unwrap());
    let fname = movie_url
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("miaw.dxr")
        .to_string();

    let dir = match read_director_file_bytes(&bytes, &fname, base_url.as_str()) {
        Ok(d) => d,
        Err(e) => {
            warn!("[MIAW] parse '{}' failed: {}", fname, e);
            return Ok(());
        }
    };

    let (tx, rx) = async_std::channel::unbounded();
    let (event_tx, event_rx) = async_std::channel::unbounded();
    let id = unsafe {
        let mut sub = DirPlayer::new(tx);
        sub.font_manager.system_font = host_system_font;
        if let Some(host) = PLAYER_OPT.as_ref() {
            if let Some(sp_ref) = &host.movie.search_paths_ref {
                sub.movie.search_paths_ref = Some(marshal_datum(host, &mut sub, sp_ref));
            }
        }
        NESTED_PLAYERS.push(Some(sub));
        NESTED_PLAYER_KEYS.push(None);
        NESTED_EVENT_TX.push(Some(event_tx));
        NESTED_PLAYERS.len()
    };

    // Sync host globals into MIAW BEFORE prepareMovie / startMovie run!
    sync_globals(0, id);

    // Record player_id and mark open BEFORE load_movie_from_dir so scripts
    // inside the MIAW (e.g. `if objectp(LevelsWindow)`) see the live window.
    unsafe {
        if let Some(idx) = find_window_idx(name) {
            let win = &mut MIAW_WINDOWS[idx];
            win.player_id = Some(id);
            win.open = true;
            win.visible = true;
        }
    }

    // Load movie inside the MIAW's active player context
    with_active_player(id, async move {
        reserve_player_mut_async(|p| Box::pin(p.load_movie_from_dir(dir))).await;
        reserve_player_mut(|p| p.play());
        crate::player::spawn_player_local(crate::player::commands::run_command_loop(rx));
        crate::player::spawn_player_local(crate::player::events::run_event_loop(event_rx));
    })
    .await;

    // Sync any globals initialized by the MIAW back to the host Stage
    sync_globals(id, 0);

    // If the caller didn't set a custom rect, size to movie rect
    unsafe {
        if let Some(idx) = find_window_idx(name) {
            let win = &mut MIAW_WINDOWS[idx];
            if win.rect.width() <= 0 || win.rect.height() <= 0 {
                if let Some(sub) = NESTED_PLAYERS.get(id - 1).and_then(|o| o.as_ref()) {
                    win.rect = IntRect::from(0, 0, sub.movie.rect.width(), sub.movie.rect.height());
                }
            }
        }
    }

    move_to_front(name);
    debug!("[MIAW] opened '{}' as nested player id={}", name, id);
    Ok(())
}

pub fn close_window(name: &str) {
    unsafe {
        if let Some(idx) = find_window_idx(name) {
            if let Some(id) = MIAW_WINDOWS[idx].player_id {
                sync_globals(id, 0);
            }
            MIAW_WINDOWS[idx].visible = false;
            MIAW_WINDOWS[idx].open = false;
        }
    }
}

pub fn forget_window(name: &str) {
    unsafe {
        let Some(idx) = find_window_idx(name) else {
            return;
        };
        let win = MIAW_WINDOWS.remove(idx);
        if let Some(id) = win.player_id {
            sync_globals(id, 0);
            if let Some(sub) = NESTED_PLAYERS.get_mut(id - 1).and_then(|o| o.as_mut()) {
                sub.is_playing = false;
                sub.sound_manager.stop_all();
            }
            if id > 0 && id <= NESTED_EVENT_TX.len() {
                NESTED_EVENT_TX[id - 1] = None;
            }
            // ALWAYS defer dropping `NESTED_PLAYERS[id - 1]` to `sweep_forgotten_windows()`
            // until the MIAW's async `play()` loop has actually exited and all scopes
            // have unwound! Dropping earlier causes a Use-After-Free in pending futures.
            if !PENDING_FORGET_IDS.iter().any(|(pid, _)| *pid == id) {
                PENDING_FORGET_IDS.push((id, 0));
            }
        }
        debug!("[MIAW] forgot window '{}'", name);
    }
}

/// Safely drop any MIAW sub-players whose frame loop has exited and whose
/// call stack is empty. Called from the host frame loop (`ACTIVE_PLAYER_ID == 0`).
pub fn sweep_forgotten_windows() {
    unsafe {
        if ACTIVE_PLAYER_ID != 0 || PENDING_FORGET_IDS.is_empty() {
            return;
        }
        let mut remaining = Vec::new();
        for (id, ticks) in PENDING_FORGET_IDS.drain(..) {
            let exited = EXITED_PLAYER_IDS.contains(&id);
            let scopes_empty = NESTED_PLAYERS
                .get(id.saturating_sub(1))
                .and_then(|o| o.as_ref())
                .map(|sub| sub.scopes.is_empty())
                .unwrap_or(true);
            if exited && scopes_empty && ticks >= 3 {
                if id > 0 && id <= NESTED_PLAYERS.len() {
                    let prev_reset = crate::player::allocator::ALLOCATOR_RESETTING;
                    crate::player::allocator::ALLOCATOR_RESETTING = true;
                    let old_sub = NESTED_PLAYERS[id - 1].take();
                    drop(old_sub);
                    crate::player::allocator::ALLOCATOR_RESETTING = prev_reset;
                }
                EXITED_PLAYER_IDS.retain(|&x| x != id);
            } else {
                remaining.push((id, ticks.saturating_add(1)));
            }
        }
        PENDING_FORGET_IDS = remaining;
    }
}

pub fn open_windows_snapshot() -> Vec<(usize, IntRect)> {
    unsafe {
        if ACTIVE_PLAYER_ID != 0 || MIAW_WINDOWS.is_empty() {
            return Vec::new();
        }
        MIAW_WINDOWS
            .iter()
            .filter(|w| w.open && w.visible)
            .filter_map(|w| w.player_id.map(|id| (id, w.rect.clone())))
            .collect()
    }
}

/// Render all open & visible MIAW windows in z-order into standalone opaque
/// RGBA bitmaps paired with their host-stage destination rects.
pub fn render_open_windows_bitmaps() -> Vec<(IntRect, Bitmap)> {
    let windows: Vec<MiawWindow> = unsafe {
        if ACTIVE_PLAYER_ID != 0 || MIAW_WINDOWS.is_empty() {
            return Vec::new();
        }
        MIAW_WINDOWS
            .iter()
            .filter(|w| w.open && w.visible && w.player_id.is_some())
            .cloned()
            .collect()
    };
    if windows.is_empty() {
        return Vec::new();
    }

    let mut out_windows = Vec::with_capacity(windows.len());
    let prev = unsafe { ACTIVE_PLAYER_ID };
    for win in windows {
        let Some(id) = win.player_id else { continue };
        let rendered_opt: Option<Bitmap> = unsafe {
            ACTIVE_PLAYER_ID = id;
            let out = match NESTED_PLAYERS.get_mut(id - 1).and_then(|o| o.as_mut()) {
                Some(sub) => {
                    let w = sub.movie.rect.width().clamp(1, 2048) as u16;
                    let h = sub.movie.rect.height().clamp(1, 2048) as u16;
                    let mut bmp = Bitmap::new(
                        w,
                        h,
                        32,
                        32,
                        8,
                        PaletteRef::BuiltIn(BuiltInPalette::SystemWin),
                    );
                    crate::rendering::render_score_to_bitmap(
                        sub,
                        &crate::player::score::ScoreRef::Stage,
                        &mut bmp,
                        None,
                        IntRect::from_size(0, 0, w as i32, h as i32),
                    );
                    for px in bmp.data.chunks_exact_mut(4) {
                        px[3] = 255;
                    }
                    Some(bmp)
                }
                None => None,
            };
            ACTIVE_PLAYER_ID = prev;
            out
        };

        if let Some(sub_bmp) = rendered_opt {
            out_windows.push((win.rect, sub_bmp));
        }
    }
    unsafe {
        ACTIVE_PLAYER_ID = prev;
    }
    out_windows
}

/// Render all open & visible MIAW windows in z-order directly onto the host
/// Stage bitmap (Canvas2D CPU path).
pub fn render_open_windows_onto(host_bitmap: &mut Bitmap) {
    let windows = render_open_windows_bitmaps();
    if windows.is_empty() {
        return;
    }
    let host_w = host_bitmap.width as i32;
    let host_h = host_bitmap.height as i32;

    for (win_rect, sub_bmp) in windows {
        let dst_x0 = win_rect.left;
        let dst_y0 = win_rect.top;
        let dst_w = win_rect.width().max(1);
        let dst_h = win_rect.height().max(1);
        let src_w = sub_bmp.width as i32;
        let src_h = sub_bmp.height as i32;

        for dy in 0..dst_h {
            let hy = dst_y0 + dy;
            if hy < 0 || hy >= host_h {
                continue;
            }
            let sy = ((dy * src_h) / dst_h).clamp(0, src_h - 1);
            for dx in 0..dst_w {
                let hx = dst_x0 + dx;
                if hx < 0 || hx >= host_w {
                    continue;
                }
                let sx = ((dx * src_w) / dst_w).clamp(0, src_w - 1);
                let si = ((sy * src_w + sx) * 4) as usize;
                let di = ((hy * host_w + hx) * 4) as usize;
                if si + 3 < sub_bmp.data.len() && di + 3 < host_bitmap.data.len() {
                    host_bitmap.data[di] = sub_bmp.data[si];
                    host_bitmap.data[di + 1] = sub_bmp.data[si + 1];
                    host_bitmap.data[di + 2] = sub_bmp.data[si + 2];
                    host_bitmap.data[di + 3] = 255;
                }
            }
        }
    }
}

/// Route a stage-coordinate mouse event to the front-most open MIAW window.
/// Returns `true` if a MIAW consumed the event (so the Stage underneath should
/// not process it). `kind`: 0=down, 1=up, 2=move.
pub fn dispatch_mouse_to_miaw(kind: u8, ix: i32, iy: i32) -> bool {
    let target: Option<(usize, i32, i32, bool)> = unsafe {
        if MIAW_WINDOWS.is_empty() {
            return false;
        }
        // Check from front-most to back-most
        let mut hit = None;
        for win in MIAW_WINDOWS.iter().rev() {
            if !win.open || !win.visible {
                continue;
            }
            let Some(id) = win.player_id else { continue };
            let sub_rect = NESTED_PLAYERS
                .get(id - 1)
                .and_then(|o| o.as_ref())
                .map(|s| s.movie.rect.clone());
            let Some(sr) = sub_rect else { continue };
            let inside = ix >= win.rect.left
                && ix < win.rect.right
                && iy >= win.rect.top
                && iy < win.rect.bottom;
            let rw = win.rect.width().max(1);
            let rh = win.rect.height().max(1);
            let sx = (ix - win.rect.left) * sr.width() / rw;
            let sy = (iy - win.rect.top) * sr.height() / rh;
            if inside {
                hit = Some((id, sx, sy, true));
                break;
            } else if hit.is_none() && kind == 2 {
                // Keep front-most MIAW's cursor updated on mouse move
                hit = Some((id, sx, sy, false));
            }
        }
        hit
    };

    let Some((id, sx, sy, consumed)) = target else {
        return false;
    };

    let prev = unsafe { ACTIVE_PLAYER_ID };
    unsafe {
        ACTIVE_PLAYER_ID = id;
    }
    reserve_player_mut(|sub| {
        sub.mouse_loc = (sx, sy);
        match kind {
            0 => sub.movie.mouse_down = true,
            1 => sub.movie.mouse_down = false,
            _ => {}
        }
    });
    let cmd = match kind {
        0 => PlayerVMCommand::MouseDown((sx, sy)),
        1 => PlayerVMCommand::MouseUp((sx, sy)),
        _ => PlayerVMCommand::MouseMove((sx, sy)),
    };
    crate::player::commands::player_dispatch(cmd);
    unsafe {
        ACTIVE_PLAYER_ID = prev;
    }
    consumed
}

/// Forward keyboard state into all open MIAW windows.
pub fn forward_key_to_miaw(is_down: bool, key: &str, code: u16) {
    let ids: Vec<usize> = unsafe {
        MIAW_WINDOWS
            .iter()
            .filter(|w| w.open && w.visible)
            .filter_map(|w| w.player_id)
            .collect()
    };
    if ids.is_empty() {
        return;
    }
    let prev = unsafe { ACTIVE_PLAYER_ID };
    for id in ids {
        unsafe {
            ACTIVE_PLAYER_ID = id;
        }
        reserve_player_mut(|sub| {
            if is_down {
                sub.keyboard_manager.key_down(key.to_string(), code);
            } else {
                sub.keyboard_manager.key_up(key, code);
            }
        });
        let cmd = if is_down {
            PlayerVMCommand::KeyDown(key.to_string(), code)
        } else {
            PlayerVMCommand::KeyUp(key.to_string(), code)
        };
        crate::player::commands::player_dispatch(cmd);
    }
    unsafe {
        ACTIVE_PLAYER_ID = prev;
    }
}
