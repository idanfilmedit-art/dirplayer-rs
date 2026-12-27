use std::collections::VecDeque;

use crate::{
    director::lingo::datum::{Datum, DatumType},
    player::{DirPlayer, ScriptError, cast_lib::CastMemberRef, cast_member::Media, reserve_player_mut, symbols::{builtin::BuiltInSymbol, symbol::Symbol}},
};

pub struct SoundMemberHandlers {}

impl SoundMemberHandlers {
    pub fn get_prop(
        player: &mut DirPlayer,
        cast_member_ref: &CastMemberRef,
        prop: Symbol,
    ) -> Result<Datum, ScriptError> {
        let member = player
            .movie
            .cast_manager
            .find_member_by_ref(cast_member_ref)
            .unwrap();
        let sound = member.member_type.as_sound().unwrap();

        match prop.into_builtin() {
            // `the media of member` is a read/write opaque media blob
            // (Director 11.5 Scripting Dictionary, `media`). The documented
            // idiom is `member(dst).media = member(src).media` to copy content
            // between members — Habbo's Dynamic Downloader uses it to clone a
            // downloaded sound into a bin member.
            Some(BuiltInSymbol::Media) => Ok(Datum::media(Media::Sound(sound.clone()))),
            Some(BuiltInSymbol::Duration) => Ok(Datum::Int(sound.info.duration as i32)),
            Some(BuiltInSymbol::SampleRate) => Ok(Datum::Int(sound.info.sample_rate as i32)),
            Some(BuiltInSymbol::SampleSize) => Ok(Datum::Int(sound.info.sample_size as i32)),
            Some(BuiltInSymbol::ChannelCount) => Ok(Datum::Int(sound.info.channels as i32)),
            Some(BuiltInSymbol::SampleCount) => Ok(Datum::Int(sound.info.sample_count as i32)),
            Some(BuiltInSymbol::Loop) => Ok(Datum::Int(if sound.info.loop_enabled { 1 } else { 0 })),
            // Cue-point properties — list of ms times and parallel names.
            // Director uses 1-based indices into these lists when firing
            // `on cuePassed`. Returned as Lingo lists so scripts can do
            // `member(N).cuePointTimes[i]`.
            Some(BuiltInSymbol::CuePointTimes) => {
                // Snapshot the times to drop the borrow on `sound` (which
                // holds `player` immutably) before re-borrowing `player`
                // mutably via alloc_datum.
                let times: Vec<u32> = sound.cue_point_times.clone();
                let items: VecDeque<_> = times.into_iter()
                    .map(|t| player.alloc_datum(Datum::Int(t as i32)))
                    .collect();
                Ok(Datum::List(DatumType::List, items, false))
            }
            Some(BuiltInSymbol::CuePointNames) => {
                let names: Vec<String> = sound.cue_point_names.clone();
                let items: VecDeque<_> = names.into_iter()
                    .map(|n| player.alloc_datum(Datum::String(n)))
                    .collect();
                Ok(Datum::List(DatumType::List, items, false))
            }
            _ => match prop.as_str().to_ascii_lowercase().as_str() {
                // Shockwave Audio (#swa) member properties
                "state" => {
                    use crate::player::handlers::datum_handlers::sound_channel::SoundStatus;
                    let swa_state = sound.swa_state;
                    if swa_state == 0 {
                        return Ok(Datum::Int(0));
                    }
                    let ch_num = if sound.swa_sound_channel > 0 {
                        sound.swa_sound_channel
                    } else {
                        1
                    };
                    let ch_idx = (ch_num - 1) as usize;
                    let state = if let Some(ch_rc) = player.sound_manager.get_channel(ch_idx) {
                        match ch_rc.borrow().status {
                            SoundStatus::Loading => 1,
                            SoundStatus::Playing => 3,
                            SoundStatus::Paused => 4,
                            SoundStatus::Queued => 1,
                            SoundStatus::Idle => {
                                if swa_state == 1 || swa_state == 3 {
                                    5
                                } else {
                                    swa_state
                                }
                            }
                        }
                    } else {
                        swa_state
                    };
                    Ok(Datum::Int(state))
                }
                "soundchannel" => Ok(Datum::Int(sound.swa_sound_channel)),
                "preloadtime" => Ok(Datum::Int(sound.swa_preload_time)),
                "bitrate" => Ok(Datum::Int(0)),
                "percentplayed" | "percentstreamed" => Ok(Datum::Int(100)),
                "volume" => Ok(Datum::Int(sound.swa_volume)),
                "url" | "streamname" | "filename" => Ok(Datum::String(sound.swa_url.clone())),
                _ => Err(ScriptError::new(format!(
                    "Cannot get castMember property {} for sound",
                    prop
                ))),
            },
        }
    }

    pub fn set_prop(
        member_ref: &CastMemberRef,
        prop: Symbol,
        value: Datum,
    ) -> Result<(), ScriptError> {
        match prop.into_builtin() {
            Some(BuiltInSymbol::Media) => {
                let media = value.media_value()?;
                let new_sound = match media {
                    Media::Sound(s) => s,
                    _ => return Err(ScriptError::new("Expected a sound media".to_string())),
                };
                reserve_player_mut(|player| {
                    let member = player
                        .movie
                        .cast_manager
                        .find_mut_member_by_ref(member_ref)
                        .ok_or_else(|| ScriptError::new("Cast member not found".to_string()))?;
                    let sound = member.member_type.as_sound_mut()
                        .ok_or_else(|| ScriptError::new("Cast member is not a sound".to_string()))?;
                    *sound = new_sound;
                    Ok(())
                })
            }
            Some(BuiltInSymbol::Loop) => {
                let loop_enabled = value.bool_value()?;
                reserve_player_mut(|player| {
                    let member = player
                        .movie
                        .cast_manager
                        .find_mut_member_by_ref(member_ref)
                        .ok_or_else(|| ScriptError::new("Cast member not found".to_string()))?;
                    let sound = member.member_type.as_sound_mut()
                        .ok_or_else(|| ScriptError::new("Cast member is not a sound".to_string()))?;
                    sound.info.loop_enabled = loop_enabled;
                    Ok(())
                })
            }
            Some(BuiltInSymbol::FileName) => {
                // Linked sound fileName setter — accept silently
                Ok(())
            }
            _ => match prop.as_str().to_ascii_lowercase().as_str() {
                // Shockwave Audio (#swa) writable properties
                "url" | "streamname" => {
                    let url = value.string_value().unwrap_or_default();
                    reserve_player_mut(|player| {
                        let member = player
                            .movie
                            .cast_manager
                            .find_mut_member_by_ref(member_ref)
                            .ok_or_else(|| ScriptError::new("Cast member not found".to_string()))?;
                        let sound = member
                            .member_type
                            .as_sound_mut()
                            .ok_or_else(|| ScriptError::new("Cast member is not a sound".to_string()))?;
                        sound.swa_url = url;
                        Ok(())
                    })
                }
                "soundchannel" => {
                    let ch = value.int_value()?;
                    reserve_player_mut(|player| {
                        let member = player
                            .movie
                            .cast_manager
                            .find_mut_member_by_ref(member_ref)
                            .ok_or_else(|| ScriptError::new("Cast member not found".to_string()))?;
                        let sound = member
                            .member_type
                            .as_sound_mut()
                            .ok_or_else(|| ScriptError::new("Cast member is not a sound".to_string()))?;
                        sound.swa_sound_channel = ch;
                        Ok(())
                    })
                }
                "preloadtime" => {
                    let pt = value.int_value()?;
                    reserve_player_mut(|player| {
                        let member = player
                            .movie
                            .cast_manager
                            .find_mut_member_by_ref(member_ref)
                            .ok_or_else(|| ScriptError::new("Cast member not found".to_string()))?;
                        let sound = member
                            .member_type
                            .as_sound_mut()
                            .ok_or_else(|| ScriptError::new("Cast member is not a sound".to_string()))?;
                        sound.swa_preload_time = pt;
                        Ok(())
                    })
                }
                "volume" => {
                    let vol = value.int_value()?;
                    reserve_player_mut(|player| {
                        let member = player
                            .movie
                            .cast_manager
                            .find_mut_member_by_ref(member_ref)
                            .ok_or_else(|| ScriptError::new("Cast member not found".to_string()))?;
                        let sound = member
                            .member_type
                            .as_sound_mut()
                            .ok_or_else(|| ScriptError::new("Cast member is not a sound".to_string()))?;
                        sound.swa_volume = vol;
                        Ok(())
                    })
                }
                "state" => {
                    let st = value.int_value()?;
                    reserve_player_mut(|player| {
                        let member = player
                            .movie
                            .cast_manager
                            .find_mut_member_by_ref(member_ref)
                            .ok_or_else(|| ScriptError::new("Cast member not found".to_string()))?;
                        let sound = member
                            .member_type
                            .as_sound_mut()
                            .ok_or_else(|| ScriptError::new("Cast member is not a sound".to_string()))?;
                        sound.swa_state = st;
                        Ok(())
                    })
                }
                _ => Err(ScriptError::new(format!(
                    "Cannot set castMember prop {} for sound",
                    prop
                ))),
            },
        }
    }
}
