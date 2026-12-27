use std::collections::HashMap;
use web_sys::HtmlCanvasElement;

use crate::player::{
    handlers::datum_handlers::cast_member_ref::CastMemberRefHandlers,
    score::{get_concrete_sprite_rect, get_sprites_at},
    sprite::CursorRef,
    DirPlayer,
};

#[derive(Clone, Debug)]
struct CursorAssetMeta {
    name: String,
    hotspot_x: i16,
    hotspot_y: i16,
}

static mut CURSOR_ASSETS: Option<HashMap<(i32, i32), CursorAssetMeta>> = None;

fn cursor_assets_map() -> &'static mut HashMap<(i32, i32), CursorAssetMeta> {
    unsafe { CURSOR_ASSETS.get_or_insert_with(HashMap::new) }
}

/// Parse Director 7/8 Cursor Asset OLE `specific_data_raw`.
/// Format: u32 BE len=6 + "cursor" + u32 fields where u32[8]=hotspot_x, u32[9]=hotspot_y.
pub fn parse_cursor_asset_ole(raw: &[u8]) -> Option<(i16, i16)> {
    if raw.len() < 10 {
        return None;
    }
    let len = u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]) as usize;
    if len != 6 || &raw[4..10] != b"cursor" {
        return None;
    }
    let (hx, hy) = if raw.len() >= 10 + 10 * 4 {
        let x = u32::from_be_bytes([raw[42], raw[43], raw[44], raw[45]]) as i16;
        let y = u32::from_be_bytes([raw[46], raw[47], raw[48], raw[49]]) as i16;
        (x, y)
    } else {
        (0, 0)
    };
    Some((hx, hy))
}

pub fn register_cursor_asset(cast_lib: i32, member_num: i32, name: String, hotspot_x: i16, hotspot_y: i16) {
    cursor_assets_map().insert(
        (cast_lib, member_num),
        CursorAssetMeta {
            name,
            hotspot_x,
            hotspot_y,
        },
    );
}

/// True if there is a visible small BITMAP sprite tracking the mouse cursor (a genuine
/// sprite-based custom cursor) so `cursor 200` (Blank) should hide the OS cursor.
/// Unscripted/unfilled Shape placeholders (e.g. Julia in Paris `CursorShape`) do NOT count.
fn has_visible_cursor_sprite(player: &DirPlayer) -> bool {
    let (mx, my) = player.mouse_loc;
    for ch in &player.movie.score.channels {
        let sp = &ch.sprite;
        if !sp.visible {
            continue;
        }
        let Some(mref) = sp.member.as_ref() else {
            continue;
        };
        let is_bitmap = player
            .movie
            .cast_manager
            .find_member_by_ref(mref)
            .map_or(false, |m| m.member_type.as_bitmap().is_some());
        if !is_bitmap {
            continue;
        }
        let rect = get_concrete_sprite_rect(player, sp);
        let w = rect.width();
        let h = rect.height();
        if w > 0 && w <= 96 && h > 0 && h <= 96 {
            let cx = (rect.left + rect.right) / 2;
            let cy = (rect.top + rect.bottom) / 2;
            if (cx - mx).abs() <= 64 && (cy - my).abs() <= 64 {
                return true;
            }
        }
    }
    false
}

/// Cache key for the native cursor: either a cast-member cursor
/// (bitmap_ref, mask_bitmap_ref, reg_point) or one of Director's numbered
/// built-ins. Kept so the CSS property is only written when it changes.
#[derive(PartialEq, Clone, Debug)]
pub enum CursorCacheKey {
    Member(Option<u32>, Option<u32>, (i16, i16)),
    System(i32),
}
pub type NativeCursorCache = Option<CursorCacheKey>;

/// Director's numbered cursors, as the CSS keyword that looks the same.
///
/// A movie sets these from rollover behaviours: `cursor(280)` on entering a
/// button and `cursor(0)` on leaving it. Checked against the Windows
/// projector's live cursor handle: over a button it is a pointing hand from
/// Director's own bitmap, matching no stock Windows cursor, and over the
/// backdrop the plain arrow. An unknown number falls back to the arrow.
fn system_cursor_css(id: i32) -> Option<&'static str> {
    match id {
        -1 | 0 => Some("default"),
        1 => Some("text"),        // I-Beam
        2 => Some("crosshair"),   // Crosshair
        3 => Some("cell"),        // Crossbar
        4 => Some("wait"),        // Watch
        200 => Some("none"),      // Blank
        254 => Some("help"),      // Help
        280 => Some("pointer"),   // Finger
        _ => Some("default"),
    }
}

/// Resolve and apply the custom cursor as a native CSS cursor on `canvas` (and
/// `document.body` so it persists during pointer-capture drag). Returns without
/// doing anything if the cursor hasn't changed since the last call (cache hit).
pub fn update_native_cursor(
    player: &mut DirPlayer,
    canvas: &HtmlCanvasElement,
    cache: &mut NativeCursorCache,
) {
    let cursor_ref = get_sprites_at(player, player.mouse_loc.0, player.mouse_loc.1)
        .into_iter()
        .find_map(|sprite_num| {
            player
                .movie
                .score
                .get_sprite(sprite_num as i16)
                .and_then(|s| s.cursor_ref.clone())
                .filter(|cr| !matches!(cr, CursorRef::System(0)))
        });
    let cursor_ref = cursor_ref.as_ref().unwrap_or(&player.cursor);
    // A numbered cursor is a CSS keyword; only a member cursor needs a bitmap
    // built into a data URL below.
    if let CursorRef::System(id) = cursor_ref {
        // Never hide the OS cursor to `none` on `cursor 200` unless pointer lock
        // is requested or an actual visible custom cursor sprite is tracking the
        // mouse on stage (prevents invisible cursors in games like Inventive Thinking).
        let effective_id = if *id == 200
            && !player.wants_pointer_lock
            && !has_visible_cursor_sprite(player)
        {
            0
        } else {
            *id
        };
        let key = CursorCacheKey::System(effective_id);
        if cache.as_ref() == Some(&key) {
            return;
        }
        match system_cursor_css(effective_id) {
            Some("default") => {
                let _ = canvas.style().remove_property("cursor");
                set_body_cursor(None);
            }
            Some(css) => {
                let _ = canvas.style().set_property("cursor", css);
                set_body_cursor(Some(css));
            }
            None => {
                let _ = canvas.style().remove_property("cursor");
                set_body_cursor(None);
            }
        }
        *cache = Some(key);
        return;
    }
    let cursor_list = match cursor_ref {
        CursorRef::Member(ids) => Some(ids),
        _ => None,
    };

    let mut cursor_hotspot_override: Option<(i16, i16)> = None;
    let first_slot = cursor_list.and_then(|ids| ids.first().copied());
    let mut cursor_bitmap_member = first_slot
        .and_then(|id| player.movie.cast_manager.find_member_by_slot_number(id as u32))
        .and_then(|m| m.member_type.as_bitmap().cloned());

    // If the slot refers to a Director 7/8 Cursor Asset OLE member (e.g. `arrow32x32`,
    // `hand32x32`), resolve its companion bitmap (`<name>bmp`) in the same cast.
    if cursor_bitmap_member.is_none() {
        if let Some(slot_id) = first_slot {
            let mref = CastMemberRefHandlers::member_ref_from_slot_number(slot_id as u32);
            if let Some(meta) = cursor_assets_map().get(&(mref.cast_lib, mref.cast_member)).cloned() {
                cursor_hotspot_override = Some((meta.hotspot_x, meta.hotspot_y));
                let clean_name = meta.name.trim_matches('\'').trim();
                let bmp_candidate = format!("{}bmp", clean_name);
                let stripped_sys = clean_name
                    .strip_suffix("Sys")
                    .or_else(|| clean_name.strip_suffix("sys"))
                    .unwrap_or("");
                if let Some(cast) = player.movie.cast_manager.casts.get((mref.cast_lib - 1).max(0) as usize) {
                    let found = cast.members.values().find(|m| {
                        m.member_type.as_bitmap().is_some()
                            && (m.name.eq_ignore_ascii_case(&bmp_candidate)
                                || m.name.eq_ignore_ascii_case(clean_name)
                                || (!stripped_sys.is_empty()
                                    && m.name.eq_ignore_ascii_case(stripped_sys)))
                    });
                    cursor_bitmap_member = found.and_then(|m| m.member_type.as_bitmap().cloned());
                }
            }
        }
    }

    let cursor_mask_member = cursor_list
        .and_then(|ids| ids.get(1).copied())
        .and_then(|id| player.movie.cast_manager.find_member_by_slot_number(id as u32))
        .and_then(|m| m.member_type.as_bitmap().cloned());

    let cursor_bitmap_member = match cursor_bitmap_member {
        Some(m) => m,
        None => {
            if cache.is_some() {
                let _ = canvas.style().remove_property("cursor");
                set_body_cursor(None);
                *cache = None;
            }
            return;
        }
    };

    let resolved_hotspot = cursor_hotspot_override.unwrap_or(cursor_bitmap_member.reg_point);
    let cache_key = CursorCacheKey::Member(
        Some(cursor_bitmap_member.image_ref),
        cursor_mask_member.as_ref().map(|m| m.image_ref),
        resolved_hotspot,
    );
    if cache.as_ref() == Some(&cache_key) {
        return;
    }

    let cursor_bitmap = match player.bitmap_manager.get_bitmap(cursor_bitmap_member.image_ref) {
        Some(b) => b,
        None => {
            let _ = canvas.style().remove_property("cursor");
            set_body_cursor(None);
            *cache = None;
            return;
        }
    };

    let palettes = player.movie.cast_manager.palettes();
    let w = cursor_bitmap.width as u32;
    let h = cursor_bitmap.height as u32;
    let mut rgba = vec![0u8; (w * h * 4) as usize];

    for y in 0..h {
        for x in 0..w {
            let (r, g, b) = cursor_bitmap.get_pixel_color(&palettes, x as u16, y as u16);
            let idx = ((y * w + x) * 4) as usize;
            rgba[idx] = r;
            rgba[idx + 1] = g;
            rgba[idx + 2] = b;
            rgba[idx + 3] = 255;
        }
    }

    if let Some(mask_member) = cursor_mask_member {
        if let Some(mask_bitmap) = player.bitmap_manager.get_bitmap(mask_member.image_ref) {
            for y in 0..h.min(mask_bitmap.height as u32) {
                for x in 0..w.min(mask_bitmap.width as u32) {
                    let (mr, mg, mb) = mask_bitmap.get_pixel_color(&palettes, x as u16, y as u16);
                    let idx = ((y * w + x) * 4) as usize;
                    // White mask pixels = transparent, black = opaque
                    if mr > 127 && mg > 127 && mb > 127 {
                        rgba[idx + 3] = 0;
                    }
                }
            }
        }
    } else if !cursor_bitmap.use_alpha {
        // Single-member cursor (e.g. Cursor Asset automask bitmap): treat pure white
        // background pixels as transparent so the cursor doesn't render as a white box.
        for y in 0..h {
            for x in 0..w {
                let idx = ((y * w + x) * 4) as usize;
                if rgba[idx] == 255 && rgba[idx + 1] == 255 && rgba[idx + 2] == 255 {
                    rgba[idx + 3] = 0;
                }
            }
        }
    }

    let mut png_bytes: Vec<u8> = Vec::new();
    {
        use image::codecs::png::PngEncoder;
        use image::ImageEncoder;
        let encoder = PngEncoder::new(&mut png_bytes);
        if encoder
            .write_image(&rgba, w, h, image::ExtendedColorType::Rgba8)
            .is_err()
        {
            return;
        }
    }
    use base64::Engine;
    let b64 = base64::engine::general_purpose::STANDARD.encode(&png_bytes);
    let data_url = format!("url(\"data:image/png;base64,{b64}\")");

    // Clamp hotspot within [0, w-1] x [0, h-1] so Chrome never rejects the CSS cursor rule.
    let hx = (resolved_hotspot.0 as i32).clamp(0, (w as i32 - 1).max(0));
    let hy = (resolved_hotspot.1 as i32).clamp(0, (h as i32 - 1).max(0));
    let cursor_css = format!("{data_url} {hx} {hy}, auto");

    let _ = canvas.style().set_property("cursor", &cursor_css);
    // Also set on document.body so the cursor persists when the outer container
    // holds pointer capture during drag (browsers use the capturing element's
    // computed cursor, which inherits from body if not explicitly set).
    set_body_cursor(Some(&cursor_css));
    *cache = Some(cache_key);
}

fn set_body_cursor(cursor_css: Option<&str>) {
    let Some(window) = web_sys::window() else { return };
    let Some(document) = window.document() else { return };
    let Some(body) = document.body() else { return };
    match cursor_css {
        Some(css) => { let _ = body.style().set_property("cursor", css); }
        None => { let _ = body.style().remove_property("cursor"); }
    }
}
