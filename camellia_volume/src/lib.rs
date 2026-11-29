// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! F5: the system volume, as Camellia presents it over setui's
//! `fuchsia.settings.Audio` (documentation/f5_audio_volume_osd.md).
//!
//! setui keeps a volume and mute **per stream** (render usage); a desktop
//! shows **one**. Camellia writes the same level and mute to every stream in
//! one `Set2`, and reads the `MEDIA` stream's as *the* level. Pure, but for
//! [`client`], the connections themselves.

pub mod client;

use fidl_fuchsia_media::AudioRenderUsage2 as Usage;
use fidl_fuchsia_settings as settings;

/// One key press: 5% (operator, 2026-11-25), so 20 presses from silent to
/// full.
pub const STEP: f32 = 0.05;

/// Every stream type setui keeps a volume for: the system volume is all of
/// them at once.
pub const USAGES: [Usage; 6] = [
    Usage::Background,
    Usage::Media,
    Usage::Interruption,
    Usage::SystemAgent,
    Usage::Communication,
    Usage::Accessibility,
];

/// The system volume: a level in [0, 1] and whether it is muted.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Volume {
    pub level: f32,
    pub muted: bool,
}

/// The system volume in setui's settings: the `MEDIA` stream's. `None` when
/// setui has not reported one (the setting is not enabled, or no stream).
pub fn of(settings: &settings::AudioSettings2) -> Option<Volume> {
    let media = settings.streams.as_ref()?.iter().find(|s| s.stream == Some(Usage::Media))?;
    let volume = media.user_volume.as_ref()?;
    Some(Volume { level: volume.level?.clamp(0.0, 1.0), muted: volume.muted.unwrap_or(false) })
}

/// The volume after one key: `direction` +1 or -1 (a media-buttons event's
/// `volume`). Lands on the 5% marks, so a level set off a mark (the slider)
/// snaps onto one; clamped to [0, 1]. An increase from muted unmutes -- the
/// user is reaching for sound; a decrease keeps the mute.
pub fn step(current: Volume, direction: i8) -> Volume {
    let marks = (1.0 / STEP).round() as i32;
    let at = (current.level / STEP).round() as i32;
    let next = (at + i32::from(direction.signum())).clamp(0, marks);
    Volume { level: next as f32 * STEP, muted: current.muted && direction <= 0 }
}

/// The one request that sets every stream to `volume`.
pub fn request(volume: Volume) -> settings::AudioSettings2 {
    let streams = USAGES
        .iter()
        .map(|usage| settings::AudioStreamSettings2 {
            stream: Some(*usage),
            source: Some(settings::AudioStreamSettingSource::User),
            user_volume: Some(settings::Volume {
                level: Some(volume.level.clamp(0.0, 1.0)),
                muted: Some(volume.muted),
                ..Default::default()
            }),
            ..Default::default()
        })
        .collect();
    settings::AudioSettings2 { streams: Some(streams), ..Default::default() }
}

/// The symbolic icon for a volume (COSMIC's set, routed `/icons`).
pub fn icon(volume: Volume) -> &'static str {
    if volume.muted || volume.level <= 0.0 {
        "audio-volume-muted-symbolic"
    } else if volume.level < 0.34 {
        "audio-volume-low-symbolic"
    } else if volume.level < 0.67 {
        "audio-volume-medium-symbolic"
    } else {
        "audio-volume-high-symbolic"
    }
}

/// How many of `segments` a level bar lights: none when muted, else the
/// level's share, rounded, so every 5% step on a 16-segment bar moves it
/// within a press or two and full lights them all.
pub fn lit(volume: Volume, segments: u32) -> u32 {
    if volume.muted {
        return 0;
    }
    (volume.level.clamp(0.0, 1.0) * segments as f32).round() as u32
}

/// A percentage for a label ("45%").
pub fn percent(volume: Volume) -> u32 {
    (volume.level.clamp(0.0, 1.0) * 100.0).round() as u32
}

/// A client's own writes in flight, against setui's reports.
///
/// A key or wheel step is shown at once and written; setui's watch then
/// reports each write in turn. A report of an *earlier* write arriving after
/// a later step must not pull the display back -- nor be the base of the
/// next step. So while a write is pending, only the report that matches it
/// (by percent and mute) is taken; others are remembered, not shown. If no
/// match comes (setui refused or rounded), [`Echo::settle`] gives up and
/// returns setui's latest report.
#[derive(Debug, Default)]
pub struct Echo {
    pending: Option<Volume>,
    latest: Option<Volume>,
}

fn same(a: Volume, b: Volume) -> bool {
    percent(a) == percent(b) && a.muted == b.muted
}

impl Echo {
    /// This client wrote `volume` (and shows it).
    pub fn wrote(&mut self, volume: Volume) {
        self.pending = Some(volume);
    }

    /// setui reported `volume`: what to show now, or `None` while it is the
    /// echo of an older write.
    pub fn reported(&mut self, volume: Volume) -> Option<Volume> {
        self.latest = Some(volume);
        match self.pending {
            Some(p) if !same(p, volume) => None,
            _ => {
                self.pending = None;
                Some(volume)
            }
        }
    }

    /// Stop waiting for the pending write: setui's latest report if it
    /// differs from what was written (a refusal), else `None`.
    pub fn settle(&mut self) -> Option<Volume> {
        let pending = self.pending.take()?;
        self.latest.filter(|l| !same(*l, pending))
    }
}

/// The output's name: the default output device's, else the first
/// output's; `None` when there is no output. Inputs are never it.
pub fn output_name(devices: &[fidl_fuchsia_media::AudioDeviceInfo]) -> Option<String> {
    let outputs = || devices.iter().filter(|d| !d.is_input);
    outputs().find(|d| d.is_default).or_else(|| outputs().next()).map(|d| d.name.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(level: f32, muted: bool) -> Volume {
        Volume { level, muted }
    }

    fn close(a: Volume, b: Volume) -> bool {
        (a.level - b.level).abs() < 1e-4 && a.muted == b.muted
    }

    fn device(name: &str, is_input: bool, is_default: bool) -> fidl_fuchsia_media::AudioDeviceInfo {
        fidl_fuchsia_media::AudioDeviceInfo {
            name: name.into(),
            unique_id: String::new(),
            token_id: 0,
            is_input,
            gain_info: fidl_fuchsia_media::AudioGainInfo {
                gain_db: 0.0,
                flags: fidl_fuchsia_media::AudioGainInfoFlags::empty(),
            },
            is_default,
        }
    }

    #[test]
    fn an_older_writes_echo_does_not_pull_the_display_back() {
        let mut e = Echo::default();
        assert_eq!(e.reported(v(0.5, false)), Some(v(0.5, false)), "nothing pending: shown");
        e.wrote(v(0.55, false));
        e.wrote(v(0.6, false));
        assert_eq!(
            e.reported(v(0.55, false)),
            None,
            "the first write's echo, after the second step"
        );
        assert_eq!(e.reported(v(0.6, false)), Some(v(0.6, false)));
        assert_eq!(e.settle(), None, "nothing pending");
        assert_eq!(
            e.reported(v(0.3, false)),
            Some(v(0.3, false)),
            "another client's change is shown"
        );
    }

    #[test]
    fn settling_after_a_refused_write_shows_setuis_value() {
        let mut e = Echo::default();
        e.reported(v(0.5, false));
        e.wrote(v(0.55, false));
        assert_eq!(e.settle(), Some(v(0.5, false)), "setui never took 55%");
        e.wrote(v(0.55, false));
        assert_eq!(e.reported(v(0.55, false)), Some(v(0.55, false)));
        e.wrote(v(0.6, false));
        e.reported(v(0.6, false));
        assert_eq!(e.settle(), None);
    }

    #[test]
    fn the_output_is_the_default_output_and_never_an_input() {
        assert_eq!(output_name(&[]), None);
        assert_eq!(output_name(&[device("Mic", true, true)]), None);
        let devices = [
            device("Mic", true, true),
            device("Speakers", false, false),
            device("Headphones", false, true),
        ];
        assert_eq!(output_name(&devices).as_deref(), Some("Headphones"));
        assert_eq!(
            output_name(&devices[..2]).as_deref(),
            Some("Speakers"),
            "no default: the first output"
        );
    }

    #[test]
    fn the_level_is_the_media_streams() {
        let settings = request(v(0.3, true));
        assert_eq!(of(&settings), Some(v(0.3, true)));
        let none = settings::AudioSettings2::default();
        assert_eq!(of(&none), None);
    }

    #[test]
    fn one_request_sets_every_stream_alike() {
        let streams = request(v(0.6, false)).streams.unwrap();
        assert_eq!(streams.len(), USAGES.len());
        for (s, usage) in streams.iter().zip(USAGES) {
            assert_eq!(s.stream, Some(usage));
            assert_eq!(s.source, Some(settings::AudioStreamSettingSource::User));
            let vol = s.user_volume.as_ref().unwrap();
            assert_eq!((vol.level, vol.muted), (Some(0.6), Some(false)));
        }
    }

    #[test]
    fn a_key_steps_five_percent_and_clamps() {
        assert!(close(step(v(0.5, false), 1), v(0.55, false)));
        assert!(close(step(v(0.5, false), -1), v(0.45, false)));
        assert!(close(step(v(1.0, false), 1), v(1.0, false)));
        assert!(close(step(v(0.0, false), -1), v(0.0, false)));
        // Off a mark (the slider): onto the next one.
        assert!(close(step(v(0.512, false), 1), v(0.55, false)));
        // Twenty presses from silent reach full, exactly.
        let mut level = v(0.0, false);
        for _ in 0..20 {
            level = step(level, 1);
        }
        assert!(close(level, v(1.0, false)));
    }

    #[test]
    fn an_increase_unmutes_and_a_decrease_keeps_the_mute() {
        assert!(close(step(v(0.4, true), 1), v(0.45, false)));
        assert!(close(step(v(0.4, true), -1), v(0.35, true)));
    }

    #[test]
    fn icons_and_segments_follow_the_level() {
        assert_eq!(icon(v(0.5, true)), "audio-volume-muted-symbolic");
        assert_eq!(icon(v(0.0, false)), "audio-volume-muted-symbolic");
        assert_eq!(icon(v(0.2, false)), "audio-volume-low-symbolic");
        assert_eq!(icon(v(0.5, false)), "audio-volume-medium-symbolic");
        assert_eq!(icon(v(0.9, false)), "audio-volume-high-symbolic");
        assert_eq!(lit(v(0.5, false), 16), 8);
        assert_eq!(lit(v(1.0, false), 16), 16);
        assert_eq!(lit(v(0.8, true), 16), 0);
        assert_eq!(percent(v(0.45, false)), 45);
    }
}
