// SPDX-License-Identifier: MIT
//! Offline render of a phrase with given settings and played keys, printed as timed events.

use arp_core::phrase::Phrase;
use arp_core::player::{
    ChangeTiming, Clock, HoldMode, KeyMode, Output, OutputKind, Player, Settings, Sink, TriggerMode, VelocityMode,
};
use std::process::ExitCode;
use std::str::FromStr;

const USAGE: &str = "\
usage: arp-render PHRASE [options] EVENT...
  options: --tempo BPM (120)  --rate HZ (48000)  --block FRAMES (256)  --seconds S (8)  --seed N
           --set NAME=VALUE  (hold, keymode, velmode, trigger, loop, playonly, unit, qvalue, qstrength,
           swing, velrate, gaterate, octrange, outoct, notelo, notehi, vello, velhi, accent, accentq,
           sfx, sfxvel, sfxkey, sdbd, sync, change)
  events (seconds): on@T:KEY:VEL  off@T:KEY  cc@T:64:VALUE
  output: \"on SECONDS KEY VELOCITY7 VELOCITY16 CHANNEL\", \"off SECONDS KEY\", \"cc SECONDS NUM VALUE\",
          \"bend SECONDS VALUE\", \"pressure SECONDS VALUE\"";

enum Played {
    On(u8, u8),
    Off(u8),
    Pedal(bool),
}

struct Print {
    rate: f64,
    base: u64,
}

impl Sink for Print {
    fn push(&mut self, o: &Output) -> bool {
        let t = (self.base + u64::from(o.frame)) as f64 / self.rate;
        match o.kind {
            OutputKind::NoteOn { key, velocity, .. } => {
                println!("on {t:.6} {key} {} {velocity} {}", (velocity >> 9).max(1), o.channel + 1);
            }
            OutputKind::NoteOff { key, .. } => println!("off {t:.6} {key}"),
            OutputKind::Control { number, value } => println!("cc {t:.6} {number} {value}"),
            OutputKind::Bend(value) => println!("bend {t:.6} {value}"),
            OutputKind::Pressure(value) => println!("pressure {t:.6} {value}"),
        }
        true
    }
}

fn number<T: FromStr>(text: &str) -> Result<T, String> {
    text.parse().map_err(|_| format!("bad number {text:?}"))
}

fn set(s: &mut Settings, assignment: &str) -> Result<(), String> {
    let (name, value) = assignment.split_once('=').ok_or("--set needs NAME=VALUE")?;
    let v: i32 = number(value)?;
    let index = v.max(0) as usize;
    match name {
        "hold" => s.hold = [HoldMode::SyncOff, HoldMode::Off, HoldMode::On][index.min(2)],
        "keymode" => {
            let modes = [KeyMode::Sort, KeyMode::Thru, KeyMode::Direct, KeyMode::SortDirect, KeyMode::ThruDirect];
            s.key_mode = modes[index.min(4)];
        }
        "velmode" => s.velocity_mode = if v != 0 { VelocityMode::Thru } else { VelocityMode::Original },
        "trigger" => s.trigger = if v != 0 { TriggerMode::Toggle } else { TriggerMode::Gate },
        "change" => s.change_timing = if v != 0 { ChangeTiming::Measure } else { ChangeTiming::Realtime },
        "loop" => s.looped = v != 0,
        "playonly" => s.play_only = v != 0,
        "unit" => s.unit = index.min(9),
        "qvalue" => s.quantize_ticks = v,
        "qstrength" => s.quantize_strength = v,
        "swing" => s.swing = v,
        "velrate" => s.velocity_rate = v,
        "gaterate" => s.gate_rate = v,
        "octrange" => s.octave_range = v,
        "outoct" => s.output_octave = v,
        "notelo" => s.note_low = v,
        "notehi" => s.note_high = v,
        "vello" => s.velocity_low = v,
        "velhi" => s.velocity_high = v,
        "accent" => s.accent_threshold = v,
        "accentq" => s.accent_quantize = v != 0,
        "sfx" => s.random_sfx = v != 0,
        "sfxvel" => s.sfx_velocity_offset = v,
        "sfxkey" => s.sfx_key_velocity = v != 0,
        "sdbd" => s.fixed_sd_bd = v != 0,
        "sync" => s.sync_quantize = v,
        _ => return Err(format!("no setting {name:?}")),
    }
    Ok(())
}

fn event(text: &str) -> Result<(f64, Played), String> {
    let bad = || format!("bad event {text:?}");
    let (kind, rest) = text.split_once('@').ok_or_else(bad)?;
    let fields: Vec<&str> = rest.split(':').collect();
    let played = match (kind, &fields[1..]) {
        ("on", [key, velocity]) => Played::On(number(key)?, number(velocity)?),
        ("off", [key]) => Played::Off(number(key)?),
        ("cc", ["64", value]) => Played::Pedal(number::<u8>(value)? >= 64),
        _ => return Err(bad()),
    };
    Ok((number(fields[0])?, played))
}

fn run() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let path = args.next().ok_or(USAGE)?;
    let text = std::fs::read(&path).map_err(|e| format!("{path}: {e}"))?;
    let phrase = Phrase::parse(&text).map_err(|e| format!("{path}: {e}"))?;
    let (mut settings, mut clock) = (Settings::default(), Clock::default());
    let (mut seconds, mut block, mut seed) = (8.0, 256u64, 1);
    let mut played = vec![];
    while let Some(arg) = args.next() {
        if !arg.starts_with("--") {
            played.push(event(&arg)?);
            continue;
        }
        let value = args.next().ok_or_else(|| format!("{arg} needs a value"))?;
        match arg.as_str() {
            "--tempo" => clock.tempo = number(&value)?,
            "--rate" => clock.sample_rate = number(&value)?,
            "--block" => block = number::<u32>(&value)?.max(1).into(),
            "--seconds" => seconds = number(&value)?,
            "--seed" => seed = number(&value)?,
            "--set" => set(&mut settings, &value)?,
            _ => return Err(format!("no option {arg}")),
        }
    }
    played.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut played = played.into_iter().map(|(t, p)| ((t * clock.sample_rate + 0.5) as u64, p)).peekable();

    let mut player = Player::new();
    player.seed(seed);
    player.set_phrase(0, Some(&phrase));
    player.set_settings(settings);
    let mut out = Print { rate: clock.sample_rate, base: 0 };
    let total = (seconds * clock.sample_rate) as u64;
    while out.base < total {
        let (start, frames) = (out.base, block.min(total - out.base));
        let mut b = player.begin(&clock, frames as u32, &mut out);
        while let Some((at, played)) = played.next_if(|p| p.0 < start + frames) {
            let frame = at.saturating_sub(start) as u32;
            match played {
                Played::On(key, velocity) => b.key_on(frame, 0, key, velocity, -1),
                Played::Off(key) => b.key_off(frame, 0, key, -1),
                Played::Pedal(down) => b.sustain(frame, 0, down),
            }
        }
        b.end();
        out.base += frames;
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}
