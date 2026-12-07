"""Prepare locally exported ONNX from the official ai-sage GigaAM-v4 CTC weights."""

import hashlib
import json
import math
import os
from pathlib import Path
import tempfile

import numpy as np
import torch
import onnxruntime as ort
from torch import nn
from torch.nn import functional as F
from transformers import AutoModel


ROOT = Path(__file__).resolve().parent
REVISION = "5b81216afa29c8b5a1a3e64c424c8416e18c1e5b"
CHECKSUM = "f82cd5d3ef5158ac0318a21c207129da04040a191ca1c49078192826e3c01eed"
SOURCE = ROOT / "models" / "gigaam-v4-official"
OUTPUT = ROOT / "models" / "gigaam-v4-onnx"


class MelGraph(nn.Module):
    """Express the official Hann / FFT / mel pipeline with portable ONNX operations."""

    def __init__(self, feature_extractor):
        super().__init__()
        self.features = feature_extractor
        mel, self.scale = feature_extractor.featurizer
        spec = mel.spectrogram
        self.hop = spec.hop_length
        self.pad = spec.n_fft // 2 if spec.center else 0
        self.freqs = spec.n_fft // 2 + 1
        indices = torch.arange(spec.n_fft, dtype=torch.float64)
        phases = 2 * math.pi * indices * indices[:self.freqs, None] / spec.n_fft
        window_delta = spec.n_fft - spec.win_length
        window = F.pad(spec.window, (window_delta // 2, (window_delta + 1) // 2))
        basis = torch.cat((phases.cos(), phases.sin())).float() * window
        self.register_buffer("basis", basis[:, None, :])
        self.register_buffer("filters", mel.mel_scale.fb.clone())

    def forward(self, audio, length):
        audio = audio.unsqueeze(1)
        if self.pad:
            audio = F.pad(audio, (self.pad, self.pad), mode="reflect")
        spectrum = F.conv1d(audio, self.basis, stride=self.hop)
        power = spectrum[:, :self.freqs].square() + spectrum[:, self.freqs:].square()
        mel = torch.matmul(power.transpose(1, 2), self.filters).transpose(1, 2)
        return self.scale(mel), self.features.out_len(length)


def main():
    with (SOURCE / "model.safetensors").open("rb") as stream:
        if hashlib.file_digest(stream, "sha256").hexdigest() != CHECKSUM:
            raise RuntimeError("The official weights failed SHA-256 verification")

    os.environ["HF_HUB_OFFLINE"] = "1"
    torch.set_num_threads(4)
    model = AutoModel.from_pretrained(
        SOURCE, local_files_only=True, trust_remote_code=True, attn_implementation="eager",
    ).float().eval()
    features = model.model.preprocessor
    mel = MelGraph(features).eval()
    OUTPUT.parent.mkdir(exist_ok=True)
    if OUTPUT.exists():
        raise FileExistsError(f"Destination already exists: {OUTPUT}")
    with tempfile.TemporaryDirectory(dir=OUTPUT.parent) as temp:
        stage = Path(temp)
        example = torch.rand(1, 16000) * 0.1
        example_len = torch.tensor([example.shape[-1]])
        with torch.inference_mode():
            torch.onnx.export(
                mel, (example, example_len), stage / "mel.onnx", dynamo=False, opset_version=17,
                input_names=["audio", "length"], output_names=["features", "lengths"],
                dynamic_axes={"audio": {1: "samples"}, "features": {2: "frames"}},
            )
            model.to_onnx(dir_path=str(stage))

            vocabulary = list(model.config.cfg["decodings"]["e2e"]["vocabulary"])
            blank = len(vocabulary)
            session_options = ort.SessionOptions()
            session_options.intra_op_num_threads = 4
            mf = ort.InferenceSession(str(stage / "mel.onnx"), session_options, providers=["CPUExecutionProvider"])
            encoder = ort.InferenceSession(str(stage / "ctc_encoder.onnx"), session_options, providers=["CPUExecutionProvider"])
            for samples in (16000, 72819, 183060):
                wav = torch.rand(1, samples) * 0.1
                length = torch.tensor([samples])
                official, official_length = features(wav, length)
                frames, lengths = mf.run(None, {"audio": wav.numpy(), "length": length.numpy()})
                np.testing.assert_array_equal(lengths, official_length.numpy())
                np.testing.assert_allclose(frames, official.numpy(), atol=2e-2, rtol=3e-3)
                enc_len, labels = encoder.run(None, {
                    encoder.get_inputs()[0].name: frames,
                    encoder.get_inputs()[1].name: lengths,
                })
                encoded, expected_len = model.model.encoder(official, official_length)
                ctc = model.model.heads["e2e"].decoder_layers[0]
                expected = ctc(encoded).argmax(1)
                valid = int(enc_len[0])
                assert valid == int(expected_len[0])
                agreement = np.mean(labels[0, 0, :valid] == expected.numpy()[0, :valid])
                if agreement < 0.985:
                    raise ValueError(f"CTC parity failed for {samples} samples: {agreement}")

        (stage / "provenance.json").write_text(json.dumps({
            "repository": "https://huggingface.co/ai-sage/GigaAM-v4",
            "revision": REVISION,
            "weights_sha256": CHECKSUM,
            "output": "e2e_ctc",
            "tokens": vocabulary,
            "blank": blank,
        }, ensure_ascii=False, indent=2), encoding="utf-8")
        final = stage / "published"
        final.mkdir()
        for file in stage.iterdir():
            if file.is_file():
                file.replace(final / file.name)
        final.rename(OUTPUT)
    print(f"Official ASR export ready at {OUTPUT}")


def export_rnnt():
    """Export the official GigaAM v4 RNN-T checkpoint using its own ONNX exporter."""
    import shutil
    from sentencepiece import SentencePieceProcessor

    revision = "9fe3ebf50c9e0cce5eed60d546938632238b6a96"
    checksum = "2c38690c38edbd9dfc2190f1a2dacdcfbea2a692078457fc145a6034c031840a"
    source = ROOT / "models" / "gigaam-v4-rnnt-official"
    output = ROOT / "models" / "gigaam-v4-rnnt-onnx"
    if output.exists():
        raise FileExistsError(output)
    with (source / "model.safetensors").open("rb") as stream:
        if hashlib.file_digest(stream, "sha256").hexdigest() != checksum:
            raise RuntimeError("The official RNN-T weights failed SHA-256 verification")
    os.environ["HF_HUB_OFFLINE"] = "1"
    torch.set_num_threads(4)
    model = AutoModel.from_pretrained(
        source, local_files_only=True, trust_remote_code=True, attn_implementation="eager",
    ).float().eval()

    with tempfile.TemporaryDirectory(dir=output.parent) as temp:
        stage = Path(temp)
        published = stage / "published"
        published.mkdir()
        example = torch.rand(1, 32000) * 0.1
        length = torch.tensor([example.shape[-1]])
        with torch.inference_mode():
            torch.onnx.export(
                MelGraph(model.model.preprocessor).eval(), (example, length),
                published / "mel.onnx", dynamo=False, opset_version=17,
                input_names=["audio", "length"], output_names=["features", "lengths"],
                dynamic_axes={"audio": {1: "samples"}, "features": {2: "frames"}},
            )
            model.to_onnx(dir_path=str(stage))
        graph_name = model.model.cfg.model_name
        (stage / f"{graph_name}_encoder.onnx").replace(published / "rnnt_encoder.onnx")
        (stage / f"{graph_name}_advance.onnx").replace(published / "rnnt_advance.onnx")
        pieces = SentencePieceProcessor(model_file=str(source / "e2e_tokenizer.model"))
        tokens = [
            "" if pieces.is_control(i) else "�" if pieces.is_unknown(i) else pieces.id_to_piece(i)
            for i in range(len(pieces))
        ]
        options = ort.SessionOptions()
        options.intra_op_num_threads = 4
        providers = ["CPUExecutionProvider"]
        mel = ort.InferenceSession(str(published / "mel.onnx"), options, providers=providers)
        encoder = ort.InferenceSession(str(published / "rnnt_encoder.onnx"), options, providers=providers)
        decoder = ort.InferenceSession(str(published / "rnnt_advance.onnx"), options, providers=providers)
        features, lengths = mel.run(None, {"audio": example.numpy(), "length": length.numpy()})
        lengths, labels = encoder.run(None, dict(zip([i.name for i in encoder.get_inputs()], [features, lengths])))
        (decoded,) = decoder.run(None, dict(zip([i.name for i in decoder.get_inputs()], [labels, lengths])))
        heads = list(model.model.heads)
        assert decoded.ndim == 3 and decoded.shape[1:] == (len(heads), 1)
        metadata = {
            "repository": "https://huggingface.co/ai-sage/GigaAM-v4",
            "revision": revision,
            "weights_sha256": checksum,
            "output": "e2e_rnnt",
            "tokens": tokens,
            "blank": len(tokens),
            "head": heads.index("e2e"),
        }
        (published / "provenance.json").write_text(json.dumps(metadata, ensure_ascii=False, indent=2), encoding="utf-8")
        shutil.copyfile(source / "LICENSE", published / "LICENSE")
        published.rename(output)
    print(f"Official RNN-T export ready at {output}")


if __name__ == "__main__":
    import sys

    if sys.argv[1:] == ["--rnnt"]:
        export_rnnt()
    elif len(sys.argv) == 1:
        main()
    else:
        raise SystemExit("Usage: export_model.py [--rnnt]")
