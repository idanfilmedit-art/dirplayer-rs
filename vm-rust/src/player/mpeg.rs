//! VisibleLight OnStage SE (`#VisibleLightOnStageSE`) MPEG video Xtra runtime.
//!
//! Renders MPEG cast members using an HTML5 `<video>` overlay positioned over
//! the stage canvas, backed by pre-transcoded `.mp4` files (served by `serve.js`
//! or the web portal when `.mpg`/`.mpeg` URLs are requested).

use crate::player::{cast_lib::CastMemberRef, DirPlayer, ACTIVE_PLAYER_ID};
use log::{debug, warn};
use std::collections::HashMap;
use wasm_bindgen::{JsCast, JsValue};

#[derive(Clone, Debug)]
pub struct MpegMemberMeta {
    pub media_file_name: String,
    pub width: u16,
    pub height: u16,
    pub center_anchor: bool,
}

struct ActiveVideoOverlay {
    element: web_sys::Element,
    src_url: String,
    member_ref: CastMemberRef,
    user_paused: bool,
    last_style: String,
    last_play_attempt_ms: f64,
    created_ms: f64,
    is_shared_unlocked: bool,
}

static mut MPEG_MEMBERS: Option<HashMap<(i32, i32), MpegMemberMeta>> = None;
static mut ACTIVE_VIDEOS: Option<HashMap<i16, ActiveVideoOverlay>> = None;

fn members_map() -> &'static mut HashMap<(i32, i32), MpegMemberMeta> {
    unsafe { MPEG_MEMBERS.get_or_insert_with(HashMap::new) }
}

fn videos_map() -> &'static mut HashMap<i16, ActiveVideoOverlay> {
    unsafe { ACTIVE_VIDEOS.get_or_insert_with(HashMap::new) }
}

pub fn register_member(cast_lib: i32, cast_member: i32, media_file_name: String, width: u16, height: u16) {
    register_member_inner(cast_lib, cast_member, media_file_name, width, height, false);
}

pub fn register_digital_video_member(cast_lib: i32, cast_member: i32, media_file_name: String, width: u16, height: u16) {
    register_member_inner(cast_lib, cast_member, media_file_name, width, height, true);
}

fn register_member_inner(
    cast_lib: i32,
    cast_member: i32,
    media_file_name: String,
    width: u16,
    height: u16,
    center_anchor: bool,
) {
    let w = if width > 0 { width } else { 360 };
    let h = if height > 0 { height } else { 240 };
    debug!(
        "[MPEG] register {}:{} media='{}' {}x{} center={}",
        cast_lib, cast_member, media_file_name, w, h, center_anchor
    );
    members_map().insert(
        (cast_lib, cast_member),
        MpegMemberMeta {
            media_file_name,
            width: w,
            height: h,
            center_anchor,
        },
    );
}

pub fn clear_cast_lib(cast_lib: i32) {
    members_map().retain(|&(cl, _), _| cl != cast_lib);
}

pub fn is_mpeg_member(member_ref: &CastMemberRef) -> bool {
    members_map().contains_key(&(member_ref.cast_lib, member_ref.cast_member))
}

pub fn get_media_file_name(member_ref: &CastMemberRef) -> String {
    members_map()
        .get(&(member_ref.cast_lib, member_ref.cast_member))
        .map(|m| m.media_file_name.clone())
        .unwrap_or_default()
}

pub fn set_media_file_name(member_ref: &CastMemberRef, name: String) {
    if let Some(meta) = members_map().get_mut(&(member_ref.cast_lib, member_ref.cast_member)) {
        meta.media_file_name = name;
    }
}

pub fn get_member_size(member_ref: &CastMemberRef) -> Option<(u16, u16)> {
    members_map()
        .get(&(member_ref.cast_lib, member_ref.cast_member))
        .map(|m| (m.width, m.height))
}

/// Extract `#VisibleLightOnStageSE` / `#VisibleLightOnStageMedia` metadata from an OLE member's `specific_data_raw`.
pub fn parse_visible_light_ole(specific_data_raw: &[u8], fallback_name: &str) -> Option<(String, u16, u16)> {
    let header_window = &specific_data_raw[..specific_data_raw.len().min(128)];
    let is_visible_light = header_window
        .windows(b"VisibleLightOnStageMedia".len())
        .any(|w| w == b"VisibleLightOnStageMedia")
        || header_window
            .windows(b"VisibleLightOnStageSE".len())
            .any(|w| w == b"VisibleLightOnStageSE");
    if !is_visible_light {
        return None;
    }
    // Path string sits at offset 152 (0x98) in OnStage SE binary payload
    let mut media_path = String::new();
    if specific_data_raw.len() > 152 {
        let slice = &specific_data_raw[152..];
        let nul = slice.iter().position(|&b| b == 0).unwrap_or(slice.len().min(260));
        let candidate = String::from_utf8_lossy(&slice[..nul]).trim().to_string();
        if !candidate.is_empty() && candidate.chars().all(|c| !c.is_control()) {
            media_path = candidate;
        }
    }
    if media_path.is_empty() {
        media_path = fallback_name.to_string();
    }
    Some((media_path, 360, 240))
}

fn find_stage_container() -> Option<web_sys::Element> {
    let doc = web_sys::window()?.document()?;
    if let Some(el) = doc.get_element_by_id("stage-wrap") {
        return Some(el);
    }
    if let Ok(Some(canvas)) = doc.query_selector("canvas") {
        if let Some(parent) = canvas.parent_element() {
            return Some(parent);
        }
    }
    doc.body().map(|b| b.unchecked_into())
}

fn set_js_prop(el: &web_sys::Element, key: &str, val: &JsValue) {
    let _ = js_sys::Reflect::set(el.as_ref(), &JsValue::from_str(key), val);
}

fn get_js_f64(el: &web_sys::Element, key: &str) -> f64 {
    js_sys::Reflect::get(el.as_ref(), &JsValue::from_str(key))
        .ok()
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0)
}

fn get_js_bool(el: &web_sys::Element, key: &str) -> bool {
    js_sys::Reflect::get(el.as_ref(), &JsValue::from_str(key))
        .ok()
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

fn has_media_error(el: &web_sys::Element) -> bool {
    js_sys::Reflect::get(el.as_ref(), &JsValue::from_str("error"))
        .map(|v| !v.is_null() && !v.is_undefined())
        .unwrap_or(false)
}

fn show_tap_hint() {
    let Some(doc) = web_sys::window().and_then(|w| w.document()) else {
        return;
    };
    if doc.get_element_by_id("compedia-video-tap-hint").is_some() {
        return;
    }
    let Some(container) = find_stage_container() else {
        return;
    };
    let Ok(pill) = doc.create_element("div") else {
        return;
    };
    pill.set_id("compedia-video-tap-hint");
    pill.set_text_content(Some("לחצו להפעלת הסרטון"));
    let _ = pill.set_attribute(
        "style",
        "position:absolute;left:50%;bottom:18px;transform:translateX(-50%);z-index:40;pointer-events:none;background:rgba(17,24,39,0.88);color:#fff;font-family:system-ui,-apple-system,sans-serif;font-size:15px;font-weight:600;padding:8px 18px;border-radius:999px;border:1px solid rgba(255,255,255,0.28);box-shadow:0 6px 20px rgba(0,0,0,0.4);direction:rtl;",
    );
    let _ = container.append_child(&pill);
}

fn remove_tap_hint() {
    if let Some(el) = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.get_element_by_id("compedia-video-tap-hint"))
    {
        if let Some(parent) = el.parent_node() {
            let _ = parent.remove_child(&el);
        }
    }
}

fn call_js_method0(el: &web_sys::Element, method: &str) {
    if let Ok(val) = js_sys::Reflect::get(el.as_ref(), &JsValue::from_str(method)) {
        if let Ok(func) = val.dyn_into::<js_sys::Function>() {
            let res = func.call0(el.as_ref());
            // Swallow autoplay Promise rejection gracefully
            if let Ok(p) = res {
                if let Ok(promise) = p.dyn_into::<js_sys::Promise>() {
                    wasm_bindgen_futures::spawn_local(async move {
                        let _ = wasm_bindgen_futures::JsFuture::from(promise).await;
                    });
                }
            }
        }
    }
}

fn bind_interaction_unmute_and_play(el: &web_sys::Element) {
    if el.has_attribute("data-unmute-bound") {
        return;
    }
    let Some(win) = web_sys::window() else {
        return;
    };
    let _ = el.set_attribute("data-unmute-bound", "1");
    let fired = std::rc::Rc::new(std::cell::Cell::new(false));
    let events = ["pointerdown", "touchstart", "keydown"];
    let opts = js_sys::Object::new();
    let _ = js_sys::Reflect::set(&opts, &JsValue::from_str("once"), &JsValue::from_bool(true));
    let _ = js_sys::Reflect::set(&opts, &JsValue::from_str("capture"), &JsValue::from_bool(true));
    let Ok(add_val) = js_sys::Reflect::get(win.as_ref(), &JsValue::from_str("addEventListener")) else {
        return;
    };
    let Ok(add_fn) = add_val.dyn_into::<js_sys::Function>() else {
        return;
    };
    for ev in events {
        let el_u = el.clone();
        let fired_c = fired.clone();
        let cb = wasm_bindgen::closure::Closure::once_into_js(move || {
            if fired_c.replace(true) {
                return;
            }
            let _ = el_u.remove_attribute("data-unmute-bound");
            set_js_prop(&el_u, "muted", &JsValue::from_bool(false));
            set_js_prop(&el_u, "defaultMuted", &JsValue::from_bool(false));
            let _ = el_u.remove_attribute("muted");
            remove_tap_hint();
            if get_js_bool(&el_u, "paused") && !get_js_bool(&el_u, "ended") && !has_media_error(&el_u) {
                call_js_method0(&el_u, "play");
            }
        });
        let _ = add_fn.call3(win.as_ref(), &JsValue::from_str(ev), cb.as_ref(), opts.as_ref());
    }
}

/// Attempt to start playback of a `<video>` element.
/// If Safari/Chrome rejects unmuted autoplay (e.g. `NotAllowedError` when
/// playback starts >10s after the last user gesture, such as `Microsco/Explain`),
/// automatically fall back to muted playback (with `defaultMuted` + `muted` attr
/// required by Safari) so `currentTime` advances, and unmute/retry on next gesture.
fn try_play_video(el: &web_sys::Element) {
    let Ok(val) = js_sys::Reflect::get(el.as_ref(), &JsValue::from_str("play")) else {
        return;
    };
    let Ok(func) = val.dyn_into::<js_sys::Function>() else {
        return;
    };
    let Ok(res) = func.call0(el.as_ref()) else {
        return;
    };
    let Ok(promise) = res.dyn_into::<js_sys::Promise>() else {
        return;
    };
    let el_clone = el.clone();
    wasm_bindgen_futures::spawn_local(async move {
        if wasm_bindgen_futures::JsFuture::from(promise).await.is_err() {
            if !get_js_bool(&el_clone, "muted") {
                warn!("[MPEG] unmuted play() rejected by browser autoplay policy — retrying muted");
                set_js_prop(&el_clone, "muted", &JsValue::from_bool(true));
                set_js_prop(&el_clone, "defaultMuted", &JsValue::from_bool(true));
                let _ = el_clone.set_attribute("muted", "");
                bind_interaction_unmute_and_play(&el_clone);
                let retry_err = match js_sys::Reflect::get(el_clone.as_ref(), &JsValue::from_str("play"))
                    .ok()
                    .and_then(|v| v.dyn_into::<js_sys::Function>().ok())
                    .and_then(|f| f.call0(el_clone.as_ref()).ok())
                    .and_then(|r| r.dyn_into::<js_sys::Promise>().ok())
                {
                    Some(p2) => wasm_bindgen_futures::JsFuture::from(p2).await.is_err(),
                    None => true,
                };
                if retry_err && get_js_bool(&el_clone, "paused") && !get_js_bool(&el_clone, "ended") {
                    show_tap_hint();
                }
            } else if get_js_bool(&el_clone, "paused") && !get_js_bool(&el_clone, "ended") {
                bind_interaction_unmute_and_play(&el_clone);
                show_tap_hint();
            }
        }
    });
}

const HIDDEN_VIDEO_STYLE: &str =
    "position:absolute;left:0px;top:0px;width:16px;height:16px;opacity:0.01;z-index:-1;pointer-events:none;";

fn take_shared_unlocked_video() -> Option<web_sys::Element> {
    let win = web_sys::window()?;
    let val = js_sys::Reflect::get(win.as_ref(), &JsValue::from_str("__COMPEDIA_UNLOCKED_VIDEO__")).ok()?;
    let el: web_sys::Element = val.dyn_into().ok()?;
    // Do not steal it if another active MPEG sprite is already using it
    let in_use = videos_map().values().any(|ov| ov.is_shared_unlocked);
    if in_use {
        return None;
    }
    Some(el)
}

fn create_video_element(url: &str) -> Option<(web_sys::Element, bool)> {
    let doc = web_sys::window()?.document()?;
    let container = find_stage_container()?;
    let (el, is_shared) = if let Some(shared) = take_shared_unlocked_video() {
        if shared.parent_node().is_none() {
            let _ = container.append_child(&shared);
        }
        (shared, true)
    } else {
        let fresh = doc.create_element("video").ok()?;
        let _ = container.append_child(&fresh);
        (fresh, false)
    };
    set_js_prop(&el, "muted", &JsValue::from_bool(false));
    set_js_prop(&el, "defaultMuted", &JsValue::from_bool(false));
    let _ = el.remove_attribute("muted");
    let _ = el.remove_attribute("data-unmute-bound");
    set_js_prop(&el, "playsInline", &JsValue::from_bool(true));
    let _ = el.set_attribute("playsinline", "");
    let _ = el.set_attribute("webkit-playsinline", "");
    set_js_prop(&el, "autoplay", &JsValue::from_bool(true));
    let _ = el.set_attribute("autoplay", "");
    set_js_prop(&el, "preload", &JsValue::from_str("auto"));
    let _ = el.set_attribute("preload", "auto");
    set_js_prop(&el, "src", &JsValue::from_str(url));
    if !el.has_attribute("data-hint-bound") {
        let _ = el.set_attribute("data-hint-bound", "1");
        let cb = wasm_bindgen::closure::Closure::wrap(Box::new(|| {
            remove_tap_hint();
        }) as Box<dyn FnMut()>);
        let _ = el.add_event_listener_with_callback("playing", cb.as_ref().unchecked_ref());
        cb.forget();
    }
    // Keep the video in-viewport behind the opaque stage canvas instead of
    // `display:none` so Chrome/Safari actively decodes and advances `currentTime`
    // while Lingo's `relocateMpegAfterLoading` waits for `currentTime > 0.1`.
    let _ = el.set_attribute("style", HIDDEN_VIDEO_STYLE);
    call_js_method0(&el, "load");
    try_play_video(&el);
    Some((el, is_shared))
}

fn remove_video(sprite_num: i16) {
    if let Some(ov) = videos_map().remove(&sprite_num) {
        let _ = ov.element.remove_attribute("data-unmute-bound");
        remove_tap_hint();
        call_js_method0(&ov.element, "pause");
        let _ = ov.element.remove_attribute("src");
        call_js_method0(&ov.element, "load");
        if ov.is_shared_unlocked {
            // Keep the Safari-blessed <video> element in the DOM hidden behind
            // the canvas so subsequent delayed videos stay unlocked for audio.
            let _ = ov.element.set_attribute("style", HIDDEN_VIDEO_STYLE);
        } else if let Some(parent) = ov.element.parent_node() {
            let _ = parent.remove_child(&ov.element);
        }
    }
}

pub fn destroy_all() {
    let keys: Vec<i16> = videos_map().keys().copied().collect();
    for k in keys {
        remove_video(k);
    }
    members_map().clear();
}

/// Synchronize active HTML5 `<video>` overlays with on-stage MPEG sprites.
/// Called every host frame (`ACTIVE_PLAYER_ID == 0`).
pub fn sync_sprite_videos(player: &DirPlayer) {
    if unsafe { ACTIVE_PLAYER_ID } != 0 {
        return;
    }

    // Track which sprites currently hold an MPEG cast member
    let mut alive_sprites: Vec<i16> = Vec::new();
    let stage_w = player.movie.rect.width().max(1);
    let stage_h = player.movie.rect.height().max(1);

    for ch in &player.movie.score.channels {
        let sp = &ch.sprite;
        let Some(member_ref) = sp.member.as_ref() else { continue };
        let Some(meta) = members_map().get(&(member_ref.cast_lib, member_ref.cast_member)).cloned() else {
            continue;
        };
        let sprite_num = sp.number as i16;
        alive_sprites.push(sprite_num);

        let url = crate::player::miaw::normalize_director_url(player, &meta.media_file_name, None);
        let need_create = match videos_map().get(&sprite_num) {
            Some(ov) => ov.src_url != url || ov.member_ref != *member_ref,
            None => true,
        };
        if need_create {
            remove_video(sprite_num);
            if let Some((el, is_shared_unlocked)) = create_video_element(&url) {
                let now = js_sys::Date::now();
                debug!("[MPEG] created <video> (shared={}) for sprite#{} ({}:{}) -> {}", is_shared_unlocked, sprite_num, member_ref.cast_lib, member_ref.cast_member, url);
                videos_map().insert(
                    sprite_num,
                    ActiveVideoOverlay {
                        element: el,
                        src_url: url,
                        member_ref: member_ref.clone(),
                        user_paused: false,
                        last_style: HIDDEN_VIDEO_STYLE.to_string(),
                        last_play_attempt_ms: now,
                        created_ms: now,
                        is_shared_unlocked,
                    },
                );
            }
        }

        if let Some(ov) = videos_map().get_mut(&sprite_num) {
            // Determine size: prefer explicit sprite width/height, then global gMpegSize, then meta
            let (w, h) = if sp.width > 10 && sp.height > 10 {
                (sp.width, sp.height)
            } else {
                // Check gMpegSize global if available
                let mut gw = 0i32;
                let mut gh = 0i32;
                for (sym, val_ref) in &player.globals {
                    if sym.as_str().eq_ignore_ascii_case("gMpegSize") {
                        if let crate::director::lingo::datum::Datum::Point(pt, _) = player.get_datum(val_ref) {
                            gw = pt[0] as i32;
                            gh = pt[1] as i32;
                        }
                        break;
                    }
                }
                if gw > 10 && gh > 10 {
                    (gw, gh)
                } else {
                    (meta.width as i32, meta.height as i32)
                }
            };

            let (x, y) = if meta.center_anchor {
                (sp.loc_h - w / 2, sp.loc_v - h / 2)
            } else {
                (sp.loc_h, sp.loc_v)
            };
            let on_stage = sp.visible
                && x > -w
                && x < stage_w
                && y > -h
                && y < stage_h;

            let style = if on_stage {
                format!(
                    "position:absolute;left:{}px;top:{}px;width:{}px;height:{}px;display:block;opacity:1;z-index:20;pointer-events:none;object-fit:fill;background:#000;",
                    x, y, w, h
                )
            } else {
                HIDDEN_VIDEO_STYLE.to_string()
            };
            let became_visible = on_stage && ov.last_style == HIDDEN_VIDEO_STYLE;
            if style != ov.last_style {
                let _ = ov.element.set_attribute("style", &style);
                ov.last_style = style;
            }
            // Retry play() immediately on becoming visible, or periodically if Chrome
            // deferred initial playback before metadata loaded and Lingo hasn't paused it.
            if !ov.user_paused && get_js_bool(&ov.element, "paused") && !get_js_bool(&ov.element, "ended") {
                let now = js_sys::Date::now();
                if became_visible || now - ov.last_play_attempt_ms >= 400.0 {
                    ov.last_play_attempt_ms = now;
                    try_play_video(&ov.element);
                }
            }
        }
    }

    // Remove overlays for sprites that switched away from MPEG (e.g. BlankVideo)
    let stale: Vec<i16> = videos_map()
        .keys()
        .copied()
        .filter(|sn| !alive_sprites.contains(sn))
        .collect();
    for sn in stale {
        remove_video(sn);
    }
}

pub fn get_current_time(sprite_num: i16) -> f64 {
    videos_map()
        .get(&sprite_num)
        .map(|ov| {
            let ct = get_js_f64(&ov.element, "currentTime");
            if ct < 0.12 && !ov.user_paused && !get_js_bool(&ov.element, "ended") {
                let ready = get_js_f64(&ov.element, "readyState");
                let elapsed = js_sys::Date::now() - ov.created_ms;
                // Break real-browser occluded-video throttling deadlock:
                // Lingo's `relocateMpegAfterLoading` waits for `currentTime > 0.1`
                // before moving the sprite on-stage, while real macOS Chrome/Safari
                // can throttle video decoding while `<video>` is hidden behind the
                // canvas (`z-index:-1`). Once the video has frame data (`readyState >= 2`)
                // or has loaded metadata for >350ms, report 0.12 so Lingo moves it
                // on-stage where it plays immediately.
                if ready >= 2.0 || (ready >= 1.0 && elapsed > 350.0) {
                    return 0.12;
                }
            }
            ct
        })
        .unwrap_or(0.0)
}

pub fn set_current_time(sprite_num: i16, seconds: f64) {
    if let Some(ov) = videos_map().get(&sprite_num) {
        set_js_prop(&ov.element, "currentTime", &JsValue::from_f64(seconds.max(0.0)));
    }
}

pub fn get_file_length(sprite_num: i16) -> f64 {
    videos_map()
        .get(&sprite_num)
        .map(|ov| {
            let d = get_js_f64(&ov.element, "duration");
            if d.is_finite() && d > 0.0 {
                d
            } else {
                999.0
            }
        })
        .unwrap_or(0.0)
}

pub fn get_playback_state(sprite_num: i16) -> &'static str {
    match videos_map().get(&sprite_num) {
        Some(ov) => {
            if get_js_bool(&ov.element, "ended") || has_media_error(&ov.element) {
                "finished"
            } else if get_js_bool(&ov.element, "paused") {
                "paused"
            } else {
                "playing"
            }
        }
        None => "finished",
    }
}

pub fn set_volume(sprite_num: i16, dir_vol: i32) {
    if let Some(ov) = videos_map().get(&sprite_num) {
        let v = (dir_vol.clamp(0, 255) as f64) / 255.0;
        set_js_prop(&ov.element, "volume", &JsValue::from_f64(v));
    }
}

pub fn get_volume(sprite_num: i16) -> i32 {
    videos_map()
        .get(&sprite_num)
        .map(|ov| (get_js_f64(&ov.element, "volume") * 255.0).round() as i32)
        .unwrap_or(255)
}

pub fn oxi_resume(sprite_num: i16) {
    if let Some(ov) = videos_map().get_mut(&sprite_num) {
        ov.user_paused = false;
        ov.last_play_attempt_ms = js_sys::Date::now();
        try_play_video(&ov.element);
    }
}

pub fn oxi_pause(sprite_num: i16) {
    if let Some(ov) = videos_map().get_mut(&sprite_num) {
        ov.user_paused = true;
        call_js_method0(&ov.element, "pause");
    }
}

pub fn oxi_rewind(sprite_num: i16) {
    if let Some(ov) = videos_map().get_mut(&sprite_num) {
        ov.user_paused = true;
        call_js_method0(&ov.element, "pause");
        set_js_prop(&ov.element, "currentTime", &JsValue::from_f64(0.0));
    }
}

pub fn oxi_stop(sprite_num: i16) {
    if let Some(ov) = videos_map().get(&sprite_num) {
        call_js_method0(&ov.element, "pause");
        set_js_prop(&ov.element, "currentTime", &JsValue::from_f64(0.0));
    }
    remove_video(sprite_num);
}

pub fn get_duration_ticks(member_ref: &CastMemberRef) -> i32 {
    for ov in videos_map().values() {
        if ov.member_ref == *member_ref {
            let d = get_js_f64(&ov.element, "duration");
            if d.is_finite() && d > 0.0 {
                return (d * 60.0).round() as i32;
            }
        }
    }
    // Keep Lingo's `movieTime >= duration` loop alive until metadata loads.
    600_000
}

pub fn get_movie_time_ticks(sprite_num: i16) -> i32 {
    videos_map()
        .get(&sprite_num)
        .map(|ov| {
            if get_js_bool(&ov.element, "ended") || has_media_error(&ov.element) {
                i32::MAX
            } else {
                (get_js_f64(&ov.element, "currentTime") * 60.0).round() as i32
            }
        })
        .unwrap_or(0)
}
