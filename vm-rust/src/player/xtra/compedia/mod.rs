//! Compedia utility Xtra (`compedia.x32`) + image buffer helpers.
//!
//! Exported static (`*`) handlers in `compedia.x32`:
//! - `GetLng` -> current Windows LCID (default 1037 = Hebrew)
//! - `GetLngCount` -> 2
//! - `SetLng integer LngId` -> 1
//! - `LngExist integer LngId` -> 1
//! - `SetPrinterPaperSize integer PaperSize` -> 1
//! - `SelectFont string font, integer size, string style, integer color` -> ""
//! - `GetDirectory` -> ""
//! - `SetDirectory string NewDirectory` -> 1
//! - `SetWindowProc integer hWnd, integer Width, integer Height, integer Depth, integer SetResLostFocus` -> 1
//! - `SetImage(destMember, srcMember [, paletteMode])` -> copies src bitmap pixels into buffer keyed by dest member
//! - `SaveImage(srcMember, filePath)` -> encodes buffer/bitmap to 24-bit BMP and persists to VFS/localStorage

use std::collections::HashMap;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::Mutex;

use base64::Engine;

use crate::{
    director::lingo::datum::Datum,
    player::{
        bitmap::bitmap::{Bitmap, BuiltInPalette, PaletteRef},
        cast_member::CastMemberType,
        reserve_player_mut, reserve_player_ref, DatumRef, ScriptError,
    },
};

const BMP_VFS_PREFIX: &str = "__COMPEDIA_BMP_B64__:";

static CURRENT_LNG_ID: AtomicI32 = AtomicI32::new(1037); // Hebrew LCID default
static BMP_BUFFERS: Mutex<Option<HashMap<(i32, i32), (u16, u16, Vec<u8>)>>> = Mutex::new(None);
static SAVED_BMPS: Mutex<Option<HashMap<String, Vec<u8>>>> = Mutex::new(None);

fn vfs_basename(path: &str) -> String {
    path.replace('\\', "/")
        .rsplit('/')
        .next()
        .unwrap_or(path)
        .to_ascii_lowercase()
}

fn encode_rgba_to_bmp24(w: u16, h: u16, rgba: &[u8]) -> Vec<u8> {
    let row_stride = (w as usize) * 3;
    let padded_stride = (row_stride + 3) & !3;
    let pixel_bytes = padded_stride * (h as usize);
    let file_size = 54 + pixel_bytes;

    let mut out = Vec::with_capacity(file_size);
    // BITMAPFILEHEADER (14 bytes)
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&(file_size as u32).to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&54u32.to_le_bytes());
    // BITMAPINFOHEADER (40 bytes)
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(w as i32).to_le_bytes());
    out.extend_from_slice(&(h as i32).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // planes
    out.extend_from_slice(&24u16.to_le_bytes()); // bpp
    out.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    out.extend_from_slice(&(pixel_bytes as u32).to_le_bytes());
    out.extend_from_slice(&2835i32.to_le_bytes());
    out.extend_from_slice(&2835i32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());

    let pad = padded_stride - row_stride;
    for y in (0..h as usize).rev() {
        for x in 0..w as usize {
            let i = (y * w as usize + x) * 4;
            let (r, g, b) = if i + 2 < rgba.len() {
                (rgba[i], rgba[i + 1], rgba[i + 2])
            } else {
                (255, 255, 255)
            };
            out.push(b);
            out.push(g);
            out.push(r);
        }
        for _ in 0..pad {
            out.push(0);
        }
    }
    out
}

fn flatten_member_rgba(
    player: &crate::player::DirPlayer,
    mref: &crate::player::cast_lib::CastMemberRef,
) -> Option<(u16, u16, Vec<u8>)> {
    let member = player.movie.cast_manager.find_member_by_ref(mref)?;
    let CastMemberType::Bitmap(bm) = &member.member_type else {
        return None;
    };
    let bmp = player.bitmap_manager.get_bitmap(bm.image_ref)?;
    if bmp.width == 0 || bmp.height == 0 {
        return None;
    }
    let palettes = player.movie.cast_manager.palettes();
    let w = bmp.width;
    let h = bmp.height;
    let mut rgba = vec![255u8; (w as usize) * (h as usize) * 4];
    for y in 0..h {
        for x in 0..w {
            let (r, g, b) = bmp.get_pixel_color(&palettes, x, y);
            let i = ((y as usize) * (w as usize) + (x as usize)) * 4;
            rgba[i] = r;
            rgba[i + 1] = g;
            rgba[i + 2] = b;
            rgba[i + 3] = 255;
        }
    }
    Some((w, h, rgba))
}

pub fn load_vfs_bmp(path: &str) -> Option<Bitmap> {
    let base = vfs_basename(path);
    let mut bytes_opt = SAVED_BMPS
        .lock()
        .ok()
        .and_then(|g| g.as_ref().and_then(|m| m.get(&base).cloned()));

    #[cfg(target_arch = "wasm32")]
    if bytes_opt.is_none() {
        if let Some(win) = web_sys::window() {
            if let Ok(Some(ls)) = win.local_storage() {
                let stored = ls.get_item(&format!("compedia_dir_vfs:{}", base)).ok().flatten();
                if let Some(val) = stored {
                    if let Some(b64) = val.strip_prefix(BMP_VFS_PREFIX) {
                        bytes_opt = base64::engine::general_purpose::STANDARD.decode(b64).ok();
                    }
                }
            }
        }
    }

    let bytes = bytes_opt?;
    let img = image::load_from_memory(&bytes).ok()?.to_rgba8();
    let (w, h) = (img.width() as u16, img.height() as u16);
    if w == 0 || h == 0 {
        return None;
    }
    let mut bmp = Bitmap::new(
        w,
        h,
        32,
        32,
        8,
        PaletteRef::BuiltIn(BuiltInPalette::SystemWin),
    );
    bmp.data = img.into_raw();
    bmp.use_alpha = false;
    bmp.trim_white_space = false;
    Some(bmp)
}

pub fn remove_vfs_bmp(path: &str) {
    let base = vfs_basename(path);
    if let Ok(mut g) = SAVED_BMPS.lock() {
        if let Some(m) = g.as_mut() {
            m.remove(&base);
        }
    }
}

pub struct CompediaXtra;

impl CompediaXtra {
    pub fn has_handler(name: &str) -> bool {
        matches!(
            name.to_ascii_lowercase().as_str(),
            "getlng"
                | "getlngcount"
                | "setlng"
                | "lngexist"
                | "setprinterpapersize"
                | "selectfont"
                | "getdirectory"
                | "setdirectory"
                | "setwindowproc"
                | "setimage"
                | "saveimage"
        )
    }

    pub fn call_handler(name: &str, args: &Vec<DatumRef>) -> Result<DatumRef, ScriptError> {
        match name.to_ascii_lowercase().as_str() {
            "getlng" => {
                let id = CURRENT_LNG_ID.load(Ordering::Relaxed);
                reserve_player_mut(|player| Ok(player.alloc_datum(Datum::Int(id))))
            }
            "getlngcount" => reserve_player_mut(|player| Ok(player.alloc_datum(Datum::Int(2)))),
            "setlng" => {
                if let Some(arg0) = args.first() {
                    let id = reserve_player_ref(|player| {
                        player.get_datum(arg0).int_value().unwrap_or(1037)
                    });
                    CURRENT_LNG_ID.store(id, Ordering::Relaxed);
                }
                reserve_player_mut(|player| Ok(player.alloc_datum(Datum::Int(1))))
            }
            "setimage" => {
                if args.len() >= 2 {
                    let copied = reserve_player_mut(|player| {
                        let dest_ref = match player.get_datum(&args[0]) {
                            Datum::CastMember(r) => r.clone(),
                            _ => return None,
                        };
                        let src_ref = match player.get_datum(&args[1]) {
                            Datum::CastMember(r) => r.clone(),
                            _ => return None,
                        };
                        let (w, h, rgba) = flatten_member_rgba(player, &src_ref)?;
                        if let Some(dest_member) = player.movie.cast_manager.find_mut_member_by_ref(&dest_ref) {
                            if let CastMemberType::Bitmap(bm) = &mut dest_member.member_type {
                                let mut bmp = Bitmap::new(
                                    w,
                                    h,
                                    32,
                                    32,
                                    8,
                                    PaletteRef::BuiltIn(BuiltInPalette::SystemWin),
                                );
                                bmp.data = rgba.clone();
                                bmp.use_alpha = false;
                                bm.info.width = w;
                                bm.info.height = h;
                                let img_ref = bm.image_ref;
                                player.bitmap_manager.replace_bitmap(img_ref, bmp);
                            }
                        }
                        Some(((dest_ref.cast_lib, dest_ref.cast_member), (w, h, rgba)))
                    });
                    if let Some((key, val)) = copied {
                        if let Ok(mut g) = BMP_BUFFERS.lock() {
                            g.get_or_insert_with(HashMap::new).insert(key, val);
                        }
                    }
                }
                reserve_player_mut(|player| Ok(player.alloc_datum(Datum::Int(1))))
            }
            "saveimage" => {
                if args.len() >= 2 {
                    let (src_ref, file_path) = reserve_player_ref(|player| {
                        let sr = match player.get_datum(&args[0]) {
                            Datum::CastMember(r) => Some(r.clone()),
                            _ => None,
                        };
                        let fp = player.get_datum(&args[1]).string_value().ok();
                        (sr, fp)
                    });
                    if let (Some(sr), Some(fp)) = (src_ref, file_path) {
                        let pixels = BMP_BUFFERS
                            .lock()
                            .ok()
                            .and_then(|g| g.as_ref().and_then(|m| m.get(&(sr.cast_lib, sr.cast_member)).cloned()))
                            .or_else(|| reserve_player_ref(|player| flatten_member_rgba(player, &sr)));
                        if let Some((w, h, rgba)) = pixels {
                            let bmp_bytes = encode_rgba_to_bmp24(w, h, &rgba);
                            let base = vfs_basename(&fp);
                            if let Ok(mut g) = SAVED_BMPS.lock() {
                                g.get_or_insert_with(HashMap::new).insert(base.clone(), bmp_bytes.clone());
                            }
                            #[cfg(target_arch = "wasm32")]
                            {
                                let encoded = format!(
                                    "{}{}",
                                    BMP_VFS_PREFIX,
                                    base64::engine::general_purpose::STANDARD.encode(&bmp_bytes)
                                );
                                if let Some(win) = web_sys::window() {
                                    if let Ok(Some(ls)) = win.local_storage() {
                                        let _ = ls.set_item(&format!("compedia_dir_vfs:{}", base), &encoded);
                                    }
                                }
                            }
                        }
                    }
                }
                reserve_player_mut(|player| Ok(player.alloc_datum(Datum::Int(1))))
            }
            "lngexist" | "setprinterpapersize" | "setdirectory" | "setwindowproc" => {
                reserve_player_mut(|player| Ok(player.alloc_datum(Datum::Int(1))))
            }
            "selectfont" | "getdirectory" => {
                reserve_player_mut(|player| Ok(player.alloc_datum(Datum::String(String::new()))))
            }
            _ => Err(ScriptError::new(format!("Compedia Xtra: no handler {}", name))),
        }
    }
}
