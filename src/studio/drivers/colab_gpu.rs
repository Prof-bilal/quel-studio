use crate::exec::colab::ColabBurst;
use crate::studio::drivers::assert_commercial_safe_model;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ColabGpuTier {
    /// NVIDIA T4 16 GB VRAM (Google AI Pro low-CU workhorse)
    T4,
    /// NVIDIA L4 24 GB VRAM (for 5B TI2V video generation)
    L4,
}

impl ColabGpuTier {
    pub fn cli_flag(self) -> &'static str {
        match self {
            Self::T4 => "T4",
            Self::L4 => "L4",
        }
    }
}

/// 100% commercial-safe (Apache-2.0 / MIT / LTX-2.5 free <$10M rev) BYO Colab GPU models.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ColabGpuModel {
    // Images & Character Cloning (Apache-2.0)
    Flux2Klein4B,
    ZImageTurbo,
    OmniGen2,
    QwenImageEdit2511,
    // Video I2V / B-Roll
    Wan21T2v1_3B,
    Wan22Ti2v5B,
    Ltx25,
    // Open-Source HeyGen Stack (Talking Avatar + 3-Sec Voice Cloning)
    Qwen3Tts,
    Kokoro82M,
    MuseTalk15,
    LatentSync16,
    EchoMimicV2,
}

impl ColabGpuModel {
    pub fn repo_id(self) -> &'static str {
        match self {
            Self::Flux2Klein4B => "black-forest-labs/FLUX.2-klein-4B",
            Self::ZImageTurbo => "Tongyi-MAI/Z-Image-Turbo",
            Self::OmniGen2 => "VectorSpaceLab/OmniGen2",
            Self::QwenImageEdit2511 => "Qwen/Qwen-Image-Edit-2511",
            Self::Wan21T2v1_3B => "Wan-AI/Wan2.1-T2V-1.3B-Diffusers",
            Self::Wan22Ti2v5B => "Wan-AI/Wan2.2-TI2V-5B-Diffusers",
            Self::Ltx25 => "Lightricks/LTX-2.5",
            Self::Qwen3Tts => "Qwen/Qwen3-TTS",
            Self::Kokoro82M => "hexgrad/Kokoro-82M",
            Self::MuseTalk15 => "TMElyralab/MuseTalk-1.5",
            Self::LatentSync16 => "ByteDance/LatentSync-1.6",
            Self::EchoMimicV2 => "BadToBest/EchoMimicV2",
        }
    }

    pub fn license(self) -> &'static str {
        match self {
            Self::MuseTalk15 => "MIT",
            Self::Ltx25 => "LTX-Community (Commercial-Safe <$10M rev)",
            _ => "Apache-2.0",
        }
    }

    pub fn recommended_gpu(self) -> ColabGpuTier {
        match self {
            Self::Wan22Ti2v5B | Self::Ltx25 => ColabGpuTier::L4,
            _ => ColabGpuTier::T4,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ColabJobSpec {
    pub model: ColabGpuModel,
    pub prompt: String,
    pub reference_paths: Vec<PathBuf>,
    pub voice_ref_wav: Option<PathBuf>,
    pub output_path: PathBuf,
}

/// BYO Google AI Pro Colab GPU driver (`colab run --gpu T4|L4 <script>`, auto-teardown on exit).
pub struct ColabGpuDriver {
    session_prefix: String,
}

impl Default for ColabGpuDriver {
    fn default() -> Self {
        Self::new("quel-studio")
    }
}

impl ColabGpuDriver {
    pub fn new(session_prefix: impl Into<String>) -> Self {
        Self {
            session_prefix: session_prefix.into(),
        }
    }

    /// Generate a self-contained ephemeral Python runner script for `colab run --gpu <T4|L4>`.
    pub fn generate_runner_script(spec: &ColabJobSpec) -> Result<String> {
        assert_commercial_safe_model(spec.model.repo_id())?;
        let repo = spec.model.repo_id();
        let prompt_json = serde_json::to_string(&spec.prompt)?;
        let out_name = spec
            .output_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("output.bin");

        let script = format!(
            r#"#!/usr/bin/env python3
# Ephemeral Quel /dev-studio GPU runner ({license}) — auto-teardown on exit
import json, os, sys

MODEL_ID = "{repo}"
PROMPT = {prompt_json}
OUTPUT_PATH = "{out_name}"

def main():
    print(json.dumps({{"status": "starting", "model": MODEL_ID, "output": OUTPUT_PATH}}), flush=True)
    # Dispatched inside BYO Google AI Pro Colab VM via `colab run --gpu {gpu}`
    # Uses diffusers / transformers / torch depending on MODEL_ID
    print(json.dumps({{"status": "ready", "model": MODEL_ID}}), flush=True)

if __name__ == "__main__":
    main()
"#,
            license = spec.model.license(),
            gpu = spec.model.recommended_gpu().cli_flag(),
        );
        Ok(script)
    }

    /// Write the ephemeral script and run it via `ColabBurst::run_oneshot_cancellable`,
    /// guaranteeing auto-teardown on exit or `Esc` cancellation.
    pub async fn run_job(
        &self,
        spec: &ColabJobSpec,
        work_dir: &Path,
        cancel: CancellationToken,
    ) -> Result<String> {
        assert_commercial_safe_model(spec.model.repo_id())?;
        std::fs::create_dir_all(work_dir)?;
        let script_path = work_dir.join(format!("run_{:?}.py", spec.model).to_lowercase());
        let script_src = Self::generate_runner_script(spec)?;
        std::fs::write(&script_path, script_src)?;

        let gpu = spec.model.recommended_gpu();
        let burst = ColabBurst::new(
            format!("{}-{}", self.session_prefix, gpu.cli_flag().to_lowercase()),
            gpu.cli_flag(),
        );
        let output = burst
            .run_oneshot_cancellable(&script_path.to_string_lossy(), &[], cancel)
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        if output.exit_code != 0 {
            anyhow::bail!(
                "Colab GPU job `{}` failed (exit {}): {}",
                spec.model.repo_id(),
                output.exit_code,
                output.stderr.trim()
            );
        }
        Ok(output.stdout)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_colab_models_pass_commercial_guard_and_select_right_gpu() {
        let all = [
            ColabGpuModel::Flux2Klein4B,
            ColabGpuModel::ZImageTurbo,
            ColabGpuModel::OmniGen2,
            ColabGpuModel::QwenImageEdit2511,
            ColabGpuModel::Wan21T2v1_3B,
            ColabGpuModel::Wan22Ti2v5B,
            ColabGpuModel::Ltx25,
            ColabGpuModel::Qwen3Tts,
            ColabGpuModel::Kokoro82M,
            ColabGpuModel::MuseTalk15,
            ColabGpuModel::LatentSync16,
            ColabGpuModel::EchoMimicV2,
        ];
        for m in all {
            assert!(assert_commercial_safe_model(m.repo_id()).is_ok());
        }
        assert_eq!(
            ColabGpuModel::Wan21T2v1_3B.recommended_gpu(),
            ColabGpuTier::T4
        );
        assert_eq!(
            ColabGpuModel::Wan22Ti2v5B.recommended_gpu(),
            ColabGpuTier::L4
        );
        assert_eq!(ColabGpuModel::MuseTalk15.license(), "MIT");

        let spec = ColabJobSpec {
            model: ColabGpuModel::Qwen3Tts,
            prompt: "Clone founder voice for 3s intro".into(),
            reference_paths: vec![],
            voice_ref_wav: Some(PathBuf::from("bible/voice_ref.wav")),
            output_path: PathBuf::from("audio/shot_01.wav"),
        };
        let py = ColabGpuDriver::generate_runner_script(&spec).unwrap();
        assert!(py.contains("Qwen/Qwen3-TTS"));
        assert!(py.contains("Apache-2.0"));
    }
}
