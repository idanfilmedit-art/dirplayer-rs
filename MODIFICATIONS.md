# Modifications Notice (GNU GPL v3, Section 5(a))

This repository provides the Corresponding Source for the modified **DirPlayer** build used by DeCompedia (`dirplayer-polyfill.js`), in accordance with GNU General Public License v3.0 (see `LICENSE`).

- **Upstream project:** https://github.com/igorlira/dirplayer-rs (GNU GPL v3)
- **Modified by:** Idan Kogan (DeCompedia)
- **Date of latest changes:** December 27, 2026

## Summary of Changes
- `vm-rust/` player, stage, rendering, cast member, and sprite lifecycle compatibility fixes (including GIF transparency handling and `beginSprite` dispatch tracking).
- `vm-rust/src/player/xtra/` compatibility modules for browser-based Director playback (`budapi`, `fileio`, `xmlparser`, and runtime shims).
- Polyfill build adjustments (`vite.config.polyfill.js`, `polyfill/`).

This repository contains **only** the DirPlayer engine source code and contains no Compedia game binaries, artwork, or proprietary assets.
