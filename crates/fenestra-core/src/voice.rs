//! Voice for the assistant, through the OpenAI API with the person's own key:
//! Whisper turns speech into text, and OpenAI's speech model reads replies
//! out loud. Audio goes from this computer to OpenAI only, never to the
//! server.
//!
//! Recording and playback belong to the front end; this module only moves
//! audio and text, so a phone app can use it too.

use std::time::Duration;

use serde::Deserialize;

const API: &str = "https://api.openai.com/v1";

/// The transcription model. Whisper, as the person asked.
pub const TRANSCRIBE_MODEL: &str = "whisper-1";
/// The speech model; it takes instructions on tone, which the assistant
/// uses to answer gently when someone sounds stressed.
pub const SPEECH_MODEL: &str = "gpt-4o-mini-tts";

/// Voices the speech model offers.
pub const VOICES: [&str; 6] = ["onyx", "echo", "alloy", "ash", "sage", "nova"];
pub const DEFAULT_VOICE: &str = "onyx";

fn client() -> anyhow::Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .timeout(Duration::from_secs(90))
        .build()?)
}

#[derive(Deserialize)]
struct ApiError {
    error: ApiErrorBody,
}

#[derive(Deserialize)]
struct ApiErrorBody {
    message: String,
}

async fn check(resp: reqwest::Response) -> anyhow::Result<reqwest::Response> {
    let status = resp.status();
    if status.is_success() {
        return Ok(resp);
    }
    let body = resp.text().await.unwrap_or_default();
    let msg = serde_json::from_str::<ApiError>(&body)
        .map(|e| e.error.message)
        .unwrap_or(body);
    Err(anyhow::anyhow!(friendly(status.as_u16(), &msg)))
}

fn friendly(status: u16, msg: &str) -> String {
    match status {
        401 => "The OpenAI key didn't work. Check it in Settings > AI assistant.".into(),
        429 => format!("OpenAI is limiting this key right now: {msg}"),
        _ => format!("OpenAI said: {msg}"),
    }
}

#[derive(Deserialize)]
struct Transcript {
    text: String,
}

/// Turns a WAV recording into text. `language` is an ISO-639-1 code like
/// "hi" or "en", or None to let Whisper decide.
pub async fn transcribe(
    api_key: &str,
    wav: Vec<u8>,
    language: Option<&str>,
) -> anyhow::Result<String> {
    let part = reqwest::multipart::Part::bytes(wav)
        .file_name("speech.wav")
        .mime_str("audio/wav")?;
    let mut form = reqwest::multipart::Form::new()
        .text("model", TRANSCRIBE_MODEL)
        .text("response_format", "json")
        .part("file", part);
    if let Some(l) = language.filter(|l| !l.is_empty()) {
        form = form.text("language", l.to_string());
    }
    let resp = client()?
        .post(format!("{API}/audio/transcriptions"))
        .bearer_auth(api_key)
        .multipart(form)
        .send()
        .await?;
    let t: Transcript = check(resp).await?.json().await?;
    Ok(t.text.trim().to_string())
}

/// Reads `text` out loud and returns a WAV file. `tone` is a short
/// instruction on how to sound, like "Calm and reassuring".
pub async fn speak(api_key: &str, text: &str, voice: &str, tone: &str) -> anyhow::Result<Vec<u8>> {
    let body = speech_request(text, voice, tone);
    let resp = client()?
        .post(format!("{API}/audio/speech"))
        .bearer_auth(api_key)
        .json(&body)
        .send()
        .await?;
    Ok(check(resp).await?.bytes().await?.to_vec())
}

fn speech_request(text: &str, voice: &str, tone: &str) -> serde_json::Value {
    let voice = if VOICES.contains(&voice) {
        voice
    } else {
        DEFAULT_VOICE
    };
    serde_json::json!({
        "model": SPEECH_MODEL,
        "voice": voice,
        "input": for_speech(text),
        "instructions": tone,
        "response_format": "wav",
    })
}

/// Strips Markdown and code so a reply reads naturally out loud, and keeps
/// it to a length worth listening to.
pub fn for_speech(text: &str) -> String {
    let mut out = String::new();
    let mut in_code = false;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with("```") {
            in_code = !in_code;
            if in_code {
                out.push_str("(code shown on screen) ");
            }
            continue;
        }
        if in_code || t.is_empty() {
            continue;
        }
        let t = t
            .trim_start_matches('#')
            .trim_start_matches("- ")
            .trim_start_matches("* ")
            .trim();
        let t: String = t
            .chars()
            .filter(|c| !matches!(c, '*' | '`' | '_'))
            .collect();
        out.push_str(t.trim());
        out.push(' ');
    }
    let out = out.trim().to_string();
    if out.chars().count() > 1200 {
        let cut: String = out.chars().take(1200).collect();
        let end = cut
            .rfind(['.', '!', '?', '।'])
            .map(|i| i + 1)
            .unwrap_or(cut.len());
        format!("{} The rest is on screen.", &cut[..end])
    } else {
        out
    }
}

/// How the assistant should sound for a mood it noticed.
pub fn tone_for(mood: &str) -> &'static str {
    match mood {
        "stressed" | "frustrated" | "angry" => {
            "Calm, steady and reassuring. Slow down a little. Warm but not syrupy."
        }
        "sad" | "tired" => "Gentle and kind, a little softer and slower.",
        "happy" | "excited" => "Upbeat and warm, with a light smile in the voice.",
        "confused" => "Patient and clear, unhurried.",
        _ => "Confident, warm and crisp, like a capable assistant. Natural pace.",
    }
}

/// Builds a 16-bit mono WAV file from samples in -1.0..1.0.
pub fn wav_from_samples(samples: &[f32], sample_rate: u32) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        let v = (s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_header_is_right() {
        let w = wav_from_samples(&[0.0, 1.0, -1.0], 16000);
        assert_eq!(&w[0..4], b"RIFF");
        assert_eq!(&w[8..16], b"WAVEfmt ");
        assert_eq!(u32::from_le_bytes(w[24..28].try_into().unwrap()), 16000);
        assert_eq!(u32::from_le_bytes(w[40..44].try_into().unwrap()), 6);
        assert_eq!(w.len(), 50);
        assert_eq!(i16::from_le_bytes([w[46], w[47]]), i16::MAX);
    }

    #[test]
    fn speech_text_drops_markdown_and_code() {
        let t = for_speech("## Disk\n- **Root** is `78%` full\n```\ndf -h\n```\nDone.");
        assert_eq!(t, "Disk Root is 78% full (code shown on screen) Done.");
    }

    #[test]
    fn speech_request_keeps_known_voices() {
        let r = speech_request("hi", "nova", "calm");
        assert_eq!(r["voice"], "nova");
        assert_eq!(r["model"], SPEECH_MODEL);
        let r = speech_request("hi", "../etc", "calm");
        assert_eq!(r["voice"], DEFAULT_VOICE);
    }
}
