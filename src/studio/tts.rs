use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TtsEngine {
    EdgeTts,
    HyperFramesTts,
    KokoroLocal,
    PiperLocal,
    ElevenLabs,
}

impl TtsEngine {
    pub fn label(self) -> &'static str {
        match self {
            Self::EdgeTts => "Edge-TTS ($0 neural · native word timestamps)",
            Self::HyperFramesTts => "HyperFrames TTS (`npx hyperframes tts` + `transcribe`)",
            Self::KokoroLocal => "Kokoro-82M ($0 offline Apache-2.0)",
            Self::PiperLocal => "Piper TTS ($0 fast local CPU)",
            Self::ElevenLabs => "ElevenLabs Studio (MCP / API)",
        }
    }

    pub fn cli_recipe(self) -> &'static str {
        match self {
            Self::EdgeTts => {
                "edge-tts --text \"<script>\" --voice en-US-AndrewNeural --write-media .quel/media/audio/voice.mp3 --write-subtitles .quel/media/audio/voice.vtt"
            }
            Self::HyperFramesTts => {
                "npx hyperframes tts --input .quel/media/audio/script.txt --output .quel/media/audio/voice.mp3 && npx hyperframes transcribe .quel/media/audio/voice.mp3 --output .quel/media/audio/subtitles.json"
            }
            Self::KokoroLocal => {
                "kokoro-tts .quel/media/audio/script.txt .quel/media/audio/voice.wav && npx hyperframes transcribe .quel/media/audio/voice.wav --output .quel/media/audio/subtitles.json"
            }
            Self::PiperLocal => {
                "piper --model en_US-lessac-medium --output_file .quel/media/audio/voice.wav < .quel/media/audio/script.txt"
            }
            Self::ElevenLabs => {
                "Use connected ElevenLabs MCP (`elevenlabs`) to synthesize `.quel/media/audio/voice.mp3` with word timestamps"
            }
        }
    }
}

/// Detect the best available $0 TTS engine on this PC automatically.
pub fn detect_best_tts_engine() -> TtsEngine {
    if crate::runtime::find_in_path("edge-tts").is_some() {
        TtsEngine::EdgeTts
    } else if crate::runtime::find_in_path("kokoro-tts").is_some() {
        TtsEngine::KokoroLocal
    } else if crate::runtime::find_in_path("piper").is_some() {
        TtsEngine::PiperLocal
    } else {
        TtsEngine::HyperFramesTts
    }
}
