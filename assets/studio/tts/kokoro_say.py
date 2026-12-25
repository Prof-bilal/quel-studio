#!/usr/bin/env python3
"""Batch local TTS: Kokoro-82M ONNX on CPU.

Reads JSONL on stdin: {"id": str, "text": str} per line.
Writes <out_dir>/<id>.wav (PCM16 @ 24kHz) and prints JSONL {"id", "path"}.

Usage: python3 kokoro_say.py --model M.onnx --voices voices.bin \
    --voice af_heart --speed 1.03 --lang en-us --out-dir DIR
"""
import argparse, json, os, sys
import numpy as np
import soundfile as sf
from kokoro_onnx import Kokoro
from kokoro_onnx.config import MAX_PHONEME_LENGTH, SAMPLE_RATE
from kokoro_onnx.trim import trim as trim_audio


def dtype_for(declared: str):
    d = declared.lower()
    if "int64" in d:
        return np.int64
    if "int32" in d:
        return np.int32
    if "float16" in d or "float" in d:
        return np.float32
    return np.float32


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--model", required=True)
    ap.add_argument("--voices", required=True)
    ap.add_argument("--voice", default="af_heart")
    ap.add_argument("--speed", type=float, default=1.0)
    ap.add_argument("--lang", default="en-us")
    ap.add_argument("--out-dir", required=True)
    args = ap.parse_args()
    os.makedirs(args.out_dir, exist_ok=True)

    kokoro = Kokoro(args.model, args.voices)
    meta = {i.name: i.type for i in kokoro.sess.get_inputs()}
    has_ids = "input_ids" in meta
    seq_key = "input_ids" if has_ids else "tokens"
    speed_dt = dtype_for(meta.get("speed", "tensor(float)"))
    style_dt = dtype_for(meta.get("style", "tensor(float)"))
    seq_dt = dtype_for(meta.get(seq_key, "tensor(int64)"))

    def synth(text: str) -> np.ndarray:
        voice = kokoro.get_voice_style(args.voice)
        phonemes = kokoro.tokenizer.phonemize(text, args.lang)
        batches = kokoro._split_phonemes(phonemes)
        chunks = []
        for ph in batches:
            ph = ph[:MAX_PHONEME_LENGTH]
            tokens = np.array(kokoro.tokenizer.tokenize(ph), dtype=np.int64)
            style = np.array(voice[len(tokens)], dtype=style_dt)
            seq = np.array([[0, *tokens.tolist(), 0]], dtype=seq_dt)
            if has_ids:
                feed = {
                    "input_ids": seq,
                    "style": style,
                    "speed": np.array([args.speed], dtype=speed_dt),
                }
            else:
                feed = {
                    "tokens": seq,
                    "style": style,
                    "speed": np.ones(1, dtype=np.float32) * args.speed,
                }
            audio = kokoro.sess.run(None, feed)[0]
            audio, _ = trim_audio(audio)
            chunks.append(audio)
        return np.concatenate(chunks) if chunks else np.zeros(0, dtype=np.float32)

    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        item = json.loads(line)
        ident, text = item["id"], item["text"]
        audio = np.asarray(synth(text), dtype=np.float32)
        if audio.ndim > 1:
            audio = audio[:, 0]
        peak = float(np.max(np.abs(audio))) if audio.size else 0.0
        if peak > 0.98:
            audio = audio * (0.98 / peak)
        out = os.path.join(args.out_dir, f"{ident}.wav")
        sf.write(out, audio, SAMPLE_RATE, subtype="PCM_16")
        print(json.dumps({"id": ident, "path": out}), flush=True)


if __name__ == "__main__":
    main()

# appended: report peak RSS (KiB) on stderr for the <600MB budget check
import resource, sys as _s
print(f"[kokoro_say] peak_rss_kib={resource.getrusage(resource.RUSAGE_SELF).ru_maxrss}", file=_s.stderr)
