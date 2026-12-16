use micfx_dsp::{db, to_db, Chain, Kind, Params};

const SR: f32 = 48000.0;

fn sine(freq: f32, amp_db: f32, seconds: f32) -> Vec<f32> {
    (0..(SR * seconds) as usize).map(|i| db(amp_db) * (2.0 * std::f32::consts::PI * freq * i as f32 / SR).sin()).collect()
}

fn peak_db(x: &[f32]) -> f32 {
    to_db(x.iter().fold(0.0f32, |m, v| m.max(v.abs())))
}

// level of a steady sine as its peak, taken from the RMS so it does not depend on where
// the samples happen to land on the wave
fn sine_db(x: &[f32]) -> f32 {
    to_db((x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt() * std::f32::consts::SQRT_2)
}

fn bypass() -> Params {
    Params { gate_on: false, eq_on: false, comp_on: false, limit_on: false, deess_on: false, denoise_on: false, ..Params::default() }
}

fn run(p: &Params, mut x: Vec<f32>) -> Vec<f32> {
    let mut chain = Chain::new(p);
    for block in x.chunks_mut(480) {
        chain.process(block);
    }
    x
}

fn tail(x: &[f32]) -> &[f32] {
    &x[x.len() / 2..]
}

#[test]
fn everything_off_is_transparent() {
    for freq in [100.0, 1000.0, 5000.0, 12000.0] {
        let out = run(&bypass(), sine(freq, -14.0, 1.0));
        assert!((sine_db(tail(&out)) + 14.0).abs() < 0.15, "{freq} Hz came out at {}", sine_db(tail(&out)));
    }
}

#[test]
fn gain_is_exact_up_to_40_db() {
    let out = run(&Params { gain: 40.0, ..bypass() }, sine(1000.0, -60.0, 0.5));
    assert!((peak_db(tail(&out)) + 20.0).abs() < 0.1);
}

#[test]
fn eq_matches_the_linux_measurement() {
    // measured on the running Linux chain: low cut 100, body +6
    let p = Params { eq_on: true, eq_lowcut: 100.0, eq_body: 6.0, ..bypass() };
    for (freq, want) in [(60.0, -4.0), (100.0, 2.5), (150.0, 3.7), (200.0, 2.8), (320.0, 0.8), (800.0, 0.0)] {
        let got = sine_db(tail(&run(&p, sine(freq, -20.0, 1.0)))) + 20.0;
        // the Linux number at 60 Hz sits on the steep part of the low cut and was read off a coarse spectrum
        assert!((got - want).abs() < if freq < 80.0 { 0.7 } else { 0.4 }, "{freq} Hz: {got:.2} dB, Linux measured {want}");
    }
}

#[test]
fn compressor_follows_threshold_and_ratio() {
    let p = Params { comp_on: true, comp_threshold: -20.0, comp_ratio: 4.0, comp_makeup: 0.0, ..bypass() };
    // RMS detector: a sine at -8 dB peak is about -11 dB RMS, 9 dB over the threshold
    let got = peak_db(tail(&run(&p, sine(1000.0, -8.0, 2.0))));
    let want = -8.0 - 9.0 * 0.75;
    assert!((got - want).abs() < 1.0, "got {got:.1}, expected about {want:.1}");
    let quiet = peak_db(tail(&run(&p, sine(1000.0, -40.0, 2.0))));
    assert!((quiet + 40.0).abs() < 0.2);
}

#[test]
fn limiter_never_exceeds_the_ceiling() {
    let p = Params { limit_on: true, limit_ceiling: -3.0, gain: 20.0, ..bypass() };
    let mut x = sine(440.0, -14.0, 1.0);
    // sudden full-scale burst after silence, the hard case
    for s in x.iter_mut().take(4800) {
        *s = 0.0;
    }
    let out = run(&p, x);
    assert!(peak_db(&out) <= -3.0 + 0.01, "peak {}", peak_db(&out));
    assert!(peak_db(tail(&out)) > -3.5);
    let below = run(&Params { gain: 0.0, ..p }, sine(440.0, -14.0, 1.0));
    assert!((peak_db(tail(&below)) + 14.0).abs() < 0.1);
}

#[test]
fn gate_closes_and_opens() {
    let p = Params { gate_on: true, gate_threshold: -40.0, ..bypass() };
    assert!(peak_db(tail(&run(&p, sine(1000.0, -60.0, 2.0)))) < -100.0);
    assert!((peak_db(tail(&run(&p, sine(1000.0, -20.0, 2.0)))) + 20.0).abs() < 0.1);
}

// a word, then silence: open for the hold, then 120 ms of fade
#[test]
fn gate_holds_then_fades() {
    let p = Params { gate_on: true, gate_threshold: -40.0, gate_hold: 200.0, ..bypass() };
    let mut input = sine(1000.0, -20.0, 0.5);
    input.extend(sine(1000.0, -60.0, 1.0));
    let out = run(&p, input);
    let ms = |t: usize| &out[24000 + t * 48..24000 + (t + 10) * 48];
    assert!(peak_db(ms(150)) > -61.0, "still open in the hold");
    assert!(peak_db(ms(300)) < -62.0 && peak_db(ms(300)) > -100.0, "fading");
    assert!(peak_db(ms(500)) < -100.0, "closed");
}

#[test]
fn deesser_only_touches_highs() {
    let off = Params { deess_on: false, deess_freq: 5000.0, ..bypass() };
    let on = Params { deess_on: true, deess_threshold: -30.0, ..off.clone() };
    for (freq, linux) in [(300.0, 0.0), (1000.0, 0.0), (7000.0, -5.3), (10000.0, -8.2)] {
        let flat = sine_db(tail(&run(&off, sine(freq, -14.0, 1.0)))) + 14.0;
        assert!(flat.abs() < 0.2, "off at {freq}: {flat}");
        let cut = sine_db(tail(&run(&on, sine(freq, -14.0, 1.0)))) + 14.0;
        println!("de-esser {freq} Hz: {cut:.1} dB (Linux measured {linux})");
        if freq < 2000.0 {
            assert!(cut.abs() < 0.3);
        } else {
            assert!(cut < -3.0);
        }
    }
}

#[test]
fn denoiser_runs_and_reports_its_delay() {
    let p = Params { denoise_on: true, denoise_strength: 0.0, ..bypass() };
    let chain = Chain::new(&p);
    assert_eq!(chain.latency(), 480 + 240);
    let out = run(&p, sine(300.0, -20.0, 1.0));
    assert!(out.iter().all(|v| v.is_finite()));
}

// printed next to numbers measured on the Linux chain, see the project notes
#[test]
fn table_for_comparison_with_linux() {
    let levels = [-30.0, -20.0, -14.0, -8.0, -3.0];
    let cases = [
        ("c4", Params { comp_on: true, comp_threshold: -20.0, comp_ratio: 4.0, comp_makeup: 0.0, ..bypass() }),
        ("c8m", Params { comp_on: true, comp_threshold: -28.0, comp_ratio: 6.0, comp_makeup: 7.0, ..bypass() }),
        ("gate", Params { gate_on: true, gate_threshold: -25.0, ..bypass() }),
    ];
    for (name, p) in cases {
        let row: Vec<String> = levels.iter().map(|&l| format!("{:.1}", sine_db(tail(&run(&p, sine(1000.0, l, 2.0)))))).collect();
        println!("rust  {name:<5} [{}]", row.join(", "));
    }
}

#[test]
fn quiet_mic_behind_a_shut_gate_wakes_up_at_once() {
    let p = Params { gate_on: true, gate_threshold: -40.0, gate_hold: 0.0, gain: 0.0, ..bypass() };
    let mut x = sine(1000.0, -80.0, 2.0);
    let start = x.len();
    x.extend(sine(1000.0, -10.0, 0.2));
    let out = run(&p, x);
    assert_eq!(peak_db(&out[start - 4800..start]), to_db(0.0));
    // the gate opens within its 5 ms attack, same as when the chain never went idle
    assert!(peak_db(&out[start + 480..start + 960]) > -12.0, "came out at {}", peak_db(&out[start + 480..start + 960]));
}

#[test]
fn presets_from_before_band_shapes_keep_their_bands() {
    let old: Params = serde_json::from_str(r#"{"eq_mode": "advanced", "eq_hp_f": 95.0, "eq_ls_g": 3.0, "eq_hs_g": -2.0}"#).unwrap();
    let bands = old.bands();
    assert_eq!(bands[0], (Kind::HighPass, 95.0, 0.0, 0.707));
    assert_eq!(bands[1], (Kind::LowShelf, 120.0, 3.0, 0.707));
    assert_eq!(bands[5], (Kind::HighShelf, 9000.0, -2.0, 0.707));
}

#[test]
fn a_notch_band_takes_out_its_frequency() {
    let mut p = Params { eq_on: true, eq_mode: "advanced".into(), ..bypass() };
    p.eq_shapes[3] = Kind::Notch;
    p.eq_p2_f = 1000.0;
    p.eq_p2_q = 4.0;
    let out = run(&p, sine(1000.0, -10.0, 1.0));
    assert!(sine_db(tail(&out)) < -40.0, "came out at {}", sine_db(tail(&out)));
    let past = run(&p, sine(3000.0, -10.0, 1.0));
    assert!((sine_db(tail(&past)) + 10.0).abs() < 0.5, "3 kHz came out at {}", sine_db(tail(&past)));
}

#[test]
fn presets_without_plugins_leave_the_plugins_in_place() {
    let mut p = Params::default();
    p.plugins.push(micfx_dsp::PluginSlot { id: 1, name: "Graillon 3".into(), on: true, ..Default::default() });
    let old_preset = Params { comp_ratio: 6.0, ..Params::default() };
    p.apply_preset(&old_preset);
    assert_eq!(p.plugins.len(), 1);
    assert_eq!(p.comp_ratio, 6.0);
    assert!(p.same_tone(&old_preset));
}

// a buzzy tone with harmonics, closer to a voice than a sine
fn buzz(freq: f32, seconds: f32) -> Vec<f32> {
    (0..(SR * seconds) as usize).map(|i| (1..12).map(|h| (2.0 * std::f32::consts::PI * freq * h as f32 * i as f32 / SR).sin() / h as f32).sum::<f32>() * 0.2).collect()
}

// the strongest repeat in the signal, as a frequency
fn pitch_of(x: &[f32]) -> f32 {
    let x = &x[..4800];
    let score = |lag: usize| x.iter().zip(&x[lag..]).map(|(a, b)| a * b).sum::<f32>() / (x.len() - lag) as f32;
    let mut lag = (50..700).max_by(|&a, &b| score(a).total_cmp(&score(b))).unwrap();
    // a tone repeats just as well at twice its period, then the half is the real one
    let half = (lag / 2 - 2..=lag / 2 + 2).max_by(|&a, &b| score(a).total_cmp(&score(b))).unwrap();
    if half >= 50 && score(half) >= score(lag) * 0.97 {
        lag = half;
    }
    SR / lag as f32
}

fn voice(pitch: f32, formant: f32, tune: f32) -> Params {
    Params { voice_on: true, voice_pitch: pitch, voice_formant: formant, voice_tune: tune, ..bypass() }
}

#[test]
fn the_voice_moves_by_the_pitch_it_is_given() {
    for (shift, want) in [(12.0, 400.0), (-12.0, 100.0), (7.0, 299.7), (-4.0, 158.7), (-9.0, 118.9), (0.0, 200.0)] {
        let out = run(&voice(shift, 0.0, 0.0), buzz(200.0, 1.5));
        let got = pitch_of(tail(&out));
        assert!((got / want - 1.0).abs() < 0.03, "{shift} semitones: wanted {want} Hz, got {got}");
    }
}

#[test]
fn formants_move_without_moving_the_pitch() {
    for formant in [-6.0, 6.0] {
        let out = run(&voice(0.0, formant, 0.0), buzz(200.0, 1.5));
        let got = pitch_of(tail(&out));
        assert!((got / 200.0 - 1.0).abs() < 0.03, "formant {formant}: pitch went to {got}");
    }
}

#[test]
fn full_tune_lands_on_the_nearest_note() {
    // 212 Hz sits between G#3 (207.65) and A3 (220), closer to G#
    let out = run(&voice(0.0, 0.0, 100.0), buzz(212.0, 1.5));
    let got = pitch_of(tail(&out));
    assert!((got / 207.65 - 1.0).abs() < 0.015, "got {got}");
}

#[test]
fn the_voice_changer_keeps_the_level() {
    let out = run(&voice(5.0, 2.0, 0.0), buzz(180.0, 1.5));
    let level = |x: &[f32]| (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt();
    let ratio = level(tail(&out)) / level(tail(&buzz(180.0, 1.5)));
    assert!((0.6..1.5).contains(&ratio), "level changed by {ratio}");
}

#[test]
fn echo_repeats_after_its_time() {
    let mut click = vec![0.0; 48000];
    click[100] = 1.0;
    let p = Params { echo_on: true, echo_time: 250.0, echo_feedback: 0.0, echo_mix: 50.0, ..bypass() };
    let out = run(&p, click);
    // the limiter's look-ahead moves both by the same amount
    let loudest = |from: usize| (from..from + 12000).max_by(|&a, &b| out[a].abs().total_cmp(&out[b].abs())).unwrap();
    let (first, repeat) = (loudest(0), loudest(6000));
    assert_eq!(repeat - first, 12000);
    assert!((out[repeat] / out[first] - 0.5).abs() < 0.05, "repeat at {}", out[repeat] / out[first]);
}

#[test]
fn reverb_rings_and_dies_away() {
    let mut x = buzz(200.0, 0.3);
    x.resize(48000 * 5, 0.0);
    let p = Params { reverb_on: true, reverb_size: 100.0, reverb_mix: 50.0, ..bypass() };
    let out = run(&p, x);
    let rms = |x: &[f32]| (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt();
    assert!(rms(&out[16000..20000]) > 0.001, "no room after the voice stopped");
    assert!(rms(&out[out.len() - 4800..]) < rms(&out[16000..20000]) * 0.05, "the room doesn't die away");
}

#[test]
fn radio_cuts_lows_and_highs() {
    let p = Params { radio_on: true, radio_drive: 0.0, ..bypass() };
    for freq in [80.0, 10000.0] {
        let out = run(&p, sine(freq, -20.0, 1.0));
        assert!(sine_db(tail(&out)) < -32.0, "{freq} Hz came through at {}", sine_db(tail(&out)));
    }
}
