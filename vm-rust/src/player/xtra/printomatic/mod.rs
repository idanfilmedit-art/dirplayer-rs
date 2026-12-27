//! PrintOMatic / PrintOMatic_Lite / PrintOMaticXtra implementation.
//!
//! Classic Compedia Director 7/8 titles (e.g. Itamar New Year `kitamar.dxr`)
//! composite artwork into a bitmap cast member (e.g. `"a4work"`), call
//! `gPrintXtra.reset()`, `gPrintXtra.append(member("a4work"))`, and
//! `gPrintXtra.print()`. In the browser sandbox we capture the appended bitmap
//! (or fall back to the live stage `<canvas>`) and trigger a direct PNG file
//! download to the user's computer, returning `1` cleanly so the game never
//! softlocks waiting on a physical printer.

use std::sync::Mutex;

use crate::{
    director::lingo::datum::Datum,
    player::{
        bitmap::bitmap::{resolve_color_ref, BuiltInPalette, PaletteRef},
        cast_lib::CastMemberRef,
        cast_member::CastMemberType,
        reserve_player_mut, reserve_player_ref, DatumRef, ScriptError,
    },
};

static LAST_APPENDED_MEMBER: Mutex<Option<CastMemberRef>> = Mutex::new(None);
static DOC_NAME: Mutex<Option<String>> = Mutex::new(None);

pub struct PrintOMaticXtra;

impl PrintOMaticXtra {
    pub fn is_xtra_name(name: &str) -> bool {
        matches!(
            name.to_lowercase().as_str(),
            "printomatic" | "printomatic_lite" | "printomaticxtra"
        )
    }

    pub fn call_handler(handler_name: &str, args: &Vec<DatumRef>) -> Result<DatumRef, ScriptError> {
        let lower = handler_name.to_lowercase();
        match lower.as_str() {
            "reset" | "newdocument" | "opendocument" => {
                if let Ok(mut g) = LAST_APPENDED_MEMBER.lock() {
                    *g = None;
                }
                reserve_player_mut(|player| Ok(player.alloc_datum(Datum::Int(1))))
            }
            "setdocumentname" => {
                if let Some(arg0) = args.first() {
                    let name = reserve_player_ref(|p| p.get_datum(arg0).string_value().ok());
                    if let Ok(mut g) = DOC_NAME.lock() {
                        *g = name;
                    }
                }
                reserve_player_mut(|player| Ok(player.alloc_datum(Datum::Int(1))))
            }
            "append" | "drawpicture" => {
                // Capture appended bitmap CastMemberRef (e.g. `member("a4work")`).
                if let Some(arg0) = args.first() {
                    let mref = reserve_player_ref(|player| match player.get_datum(arg0) {
                        Datum::CastMember(r) => Some(r.clone()),
                        _ => None,
                    });
                    if let Some(r) = mref {
                        if let Ok(mut g) = LAST_APPENDED_MEMBER.lock() {
                            *g = Some(r);
                        }
                    }
                }
                reserve_player_mut(|player| Ok(player.alloc_datum(Datum::Int(1))))
            }
            "print" | "printstage" | "printmember" | "printpict" => {
                // If an explicit member was passed to printMember/printPict, prefer it.
                let explicit_member = args.first().and_then(|arg0| {
                    reserve_player_ref(|player| match player.get_datum(arg0) {
                        Datum::CastMember(r) => Some(r.clone()),
                        _ => None,
                    })
                });
                let target_member = explicit_member.or_else(|| {
                    LAST_APPENDED_MEMBER.lock().ok().and_then(|g| g.clone())
                });
                #[cfg(target_arch = "wasm32")]
                {
                    trigger_browser_png_download(target_member.as_ref());
                }
                #[cfg(not(target_arch = "wasm32"))]
                {
                    let _ = target_member;
                }
                reserve_player_mut(|player| Ok(player.alloc_datum(Datum::Int(1))))
            }
            // Registration / setup / layout methods — return 1 (success)
            "register" | "newpage" | "dojobsetup" | "dopagesetup" | "printpreview"
            | "setlandscapemode" | "setpagesetup" | "setmargins"
            | "settextfont" | "settextsize" | "settextstyle" | "setcolor"
            | "setprogresspict" | "setprogressloc" | "hidemessages" | "showmessages"
            | "appendfile" | "drawtext" | "drawrect" | "drawline" | "drawoval"
            | "drawroundrect" | "dispose" | "forget" | "printfile" => {
                reserve_player_mut(|player| Ok(player.alloc_datum(Datum::Int(1))))
            }
            "getlasterror" | "geterror" | "getstatus" => {
                reserve_player_mut(|player| Ok(player.alloc_datum(Datum::Int(0))))
            }
            // Page geometry defaults (US Letter @ 72dpi)
            "getpagewidth" => reserve_player_mut(|player| Ok(player.alloc_datum(Datum::Int(612)))),
            "getpageheight" => reserve_player_mut(|player| Ok(player.alloc_datum(Datum::Int(792)))),
            "getnumberofpages" => reserve_player_mut(|player| Ok(player.alloc_datum(Datum::Int(1)))),
            "getpagerect" | "pmgetpagerect" => reserve_player_mut(|player| {
                Ok(player.alloc_datum(Datum::Rect([0.0, 0.0, 612.0, 792.0], 0)))
            }),
            "getmargins" => reserve_player_mut(|player| {
                Ok(player.alloc_datum(Datum::Rect([36.0, 36.0, 36.0, 36.0], 0)))
            }),
            "getprintername" => {
                reserve_player_mut(|player| Ok(player.alloc_datum(Datum::String("Save as PNG".to_string()))))
            }
            "getversion" | "version" | "pmversion" | "interface" => {
                reserve_player_mut(|player| Ok(player.alloc_datum(Datum::String("1.0".to_string()))))
            }
            _ => Ok(DatumRef::Void),
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn trigger_browser_png_download(member_ref: Option<&CastMemberRef>) {
    use wasm_bindgen::JsCast;

    let Some(win) = web_sys::window() else { return };
    let Some(doc) = win.document() else { return };

    let filename = DOC_NAME
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .filter(|s| !s.trim().is_empty())
        .map(|s| {
            let clean: String = s
                .chars()
                .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
                .collect();
            format!("{}.png", clean)
        })
        .unwrap_or_else(|| "compedia-artwork.png".to_string());

    // Try exporting the appended bitmap member (e.g. `a4work`) to RGBA first.
    let exported_rgba: Option<(u32, u32, Vec<u8>)> = member_ref.and_then(|mref| {
        reserve_player_ref(|player| {
            let member = player.movie.cast_manager.find_member_by_ref(mref)?;
            let CastMemberType::Bitmap(bm) = &member.member_type else {
                return None;
            };
            let bmp = player.bitmap_manager.get_bitmap(bm.image_ref)?;
            if bmp.width == 0 || bmp.height == 0 {
                return None;
            }
            let w = bmp.width as u32;
            let h = bmp.height as u32;
            let palettes = player.movie.cast_manager.palettes();
            let mut rgba = vec![255u8; (w * h * 4) as usize];
            for y in 0..bmp.height {
                for x in 0..bmp.width {
                    let (r, g, b) = bmp.get_pixel_color(&palettes, x, y);
                    let idx = ((y as u32 * w + x as u32) * 4) as usize;
                    rgba[idx] = r;
                    rgba[idx + 1] = g;
                    rgba[idx + 2] = b;
                    rgba[idx + 3] = 255;
                }
            }
            Some((w, h, rgba))
        })
    });

    let data_url: Option<String> = if let Some((w, h, rgba)) = exported_rgba {
        doc.create_element("canvas")
            .ok()
            .and_then(|el| el.dyn_into::<web_sys::HtmlCanvasElement>().ok())
            .and_then(|cvs| {
                cvs.set_width(w);
                cvs.set_height(h);
                let ctx = cvs
                    .get_context("2d")
                    .ok()
                    .flatten()
                    .and_then(|c| c.dyn_into::<web_sys::CanvasRenderingContext2d>().ok())?;
                let clamped = wasm_bindgen::Clamped(rgba.as_slice());
                let img_data = web_sys::ImageData::new_with_u8_clamped_array_and_sh(clamped, w, h).ok()?;
                ctx.put_image_data(&img_data, 0.0, 0.0).ok()?;
                cvs.to_data_url_with_type("image/png").ok()
            })
    } else {
        // Fallback: snapshot the live stage canvas
        doc.query_selector("canvas")
            .ok()
            .flatten()
            .and_then(|el| el.dyn_into::<web_sys::HtmlCanvasElement>().ok())
            .and_then(|cvs| cvs.to_data_url_with_type("image/png").ok())
    };

    let Some(url) = data_url else { return };
    if let Ok(a_el) = doc.create_element("a") {
        let _ = a_el.set_attribute("href", &url);
        let _ = a_el.set_attribute("download", &filename);
        let _ = a_el.set_attribute("style", "display:none");
        if let Some(body) = doc.body() {
            let _ = body.append_child(&a_el);
            if let Ok(html_a) = a_el.clone().dyn_into::<web_sys::HtmlElement>() {
                html_a.click();
            }
            let _ = body.remove_child(&a_el);
        }
    }
    let _ = (resolve_color_ref, BuiltInPalette::SystemWin, PaletteRef::BuiltIn(BuiltInPalette::SystemWin));
}
