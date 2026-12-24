//! 语音一路对真实服务的端到端检查。默认跳过：设了 `DIORAMA_TTS_LIVE_ENDPOINT`
//! （OpenAI 兼容，到 `/v1` 为止）才跑。
//!
//! 服务端要有两个声音：`DIORAMA_TTS_LIVE_VOICE_A`（默认 `a`）当默认读法，
//! `DIORAMA_TTS_LIVE_VOICE_B`（默认 `b`）当「冷笑」语气的变体。产出的音频写到
//! `DIORAMA_TTS_LIVE_OUT`（默认临时目录）下，方便人耳复核。
#![cfg(feature = "llm-http")]

use std::time::Instant;

use dio_app::tts_lane::TtsLane;
use dio_tts::VoiceProfile;
use serde_json::json;

#[test]
fn a_line_is_read_segment_by_segment_with_the_tone_variant_and_cached() {
    let Ok(endpoint) = std::env::var("DIORAMA_TTS_LIVE_ENDPOINT") else {
        eprintln!("skip: DIORAMA_TTS_LIVE_ENDPOINT unset");
        return;
    };
    let voice_a = std::env::var("DIORAMA_TTS_LIVE_VOICE_A").unwrap_or_else(|_| "a".into());
    let voice_b = std::env::var("DIORAMA_TTS_LIVE_VOICE_B").unwrap_or_else(|_| "b".into());
    let out = std::env::var("DIORAMA_TTS_LIVE_OUT")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir().join("dio_tts_live"));
    let cache = out.join("cache");
    let _ = std::fs::remove_dir_all(&cache);
    std::fs::create_dir_all(&out).unwrap();

    let settings = dio_app::config::Settings {
        tts_endpoint: Some(endpoint),
        ..dio_app::config::Settings::default()
    };
    let lane = TtsLane::from_settings(&settings).expect("lane");
    let profile: VoiceProfile = serde_json::from_value(json!({
        "voice": voice_a,
        "tones": [{"name": "冷笑", "keywords": ["冷笑"], "voice": voice_b}]
    }))
    .unwrap();

    // 屏幕上那句：括号是动作，不读；第二个括号带「冷笑」，后面那句换声音。
    let line = "（倚在殿柱边，声音轻慢）散了，走吧。（冷笑一声）他们看人的眼神能把石头看出缝来。";
    let segs = dio_tts::segments(line);
    assert_eq!(segs.len(), 2, "{segs:?}");

    for (i, seg) in segs.iter().enumerate() {
        let t = Instant::now();
        let audio = lane.speak(&profile, &seg.text, &seg.cue, Some(&cache)).expect("speak");
        eprintln!(
            "seg {i}: {:?} cue={:?} tone={:?} bytes={} {:.1}s",
            seg.text,
            seg.cue,
            audio.tone,
            audio.bytes.len(),
            t.elapsed().as_secs_f32()
        );
        assert!(!audio.cached);
        assert_eq!(&audio.bytes[..4], b"RIFF");
        assert_eq!(audio.tone.as_deref(), if i == 1 { Some("冷笑") } else { None });
        std::fs::write(out.join(format!("seg{i}.wav")), &audio.bytes).unwrap();

        let again = lane.speak(&profile, &seg.text, &seg.cue, Some(&cache)).expect("cached");
        assert!(again.cached, "second read comes from the cache");
        assert_eq!(again.bytes, audio.bytes);
    }
}
