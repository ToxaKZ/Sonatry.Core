"""Read counted float32 PCM blocks from stdin and reply with one JSON line each."""
import contextlib
import json
import struct
import sys
from pathlib import Path


def recognize(model_directory, language, threads, respond):
    import numpy as np
    import torch
    from transformers import GenerationConfig, WhisperForConditionalGeneration, WhisperProcessor

    torch.set_num_threads(threads)
    options = {"local_files_only": True, "trust_remote_code": False}
    processor = WhisperProcessor.from_pretrained(model_directory, **options)
    model = WhisperForConditionalGeneration.from_pretrained(
        model_directory, **options, use_safetensors=True, dtype=torch.float32
    ).eval()

    # Preserve the checkpoint's language and task IDs, including custom tokenizers.
    config = json.loads((model_directory / "generation_config.json").read_text(encoding="utf-8"))
    config.pop("_from_model_config", None)
    generation = GenerationConfig.from_dict(config)
    languages = {
        token_id: token.removeprefix("<|").removesuffix("|>")
        for token, token_id in (getattr(generation, "lang_to_id", None) or {}).items()
    }
    tasks = getattr(generation, "task_to_id", None) or {}
    if language != "auto":
        if language in languages.values():
            generation.language = language
        elif language != "en" or getattr(generation, "is_multilingual", None) is not False:
            raise ValueError(f"The checkpoint does not support the requested language {language}.")
    if "transcribe" in tasks:
        generation.task = "transcribe"
    prompt_ids = {generation.decoder_start_token_id, getattr(generation, "no_timestamps_token_id", None)}
    prompt_ids.update(languages)
    prompt_ids.update(tasks.values())
    respond({"type": "ready"})

    source = sys.stdin.buffer
    while header := source.read(4):
        (count,) = struct.unpack("<I", header)
        if not 1 <= count <= 480_000:
            raise ValueError("Invalid 16 kHz PCM block size.")
        block = source.read(count * 4)
        if len(block) != count * 4:
            raise ValueError("Incomplete PCM block.")
        inputs = processor(
            np.frombuffer(block, dtype="<f4"), sampling_rate=16_000,
            return_tensors="pt", return_attention_mask=True,
        )
        with torch.inference_mode():
            output = model.generate(**inputs, generation_config=generation)
        tokens = output[0].tolist()
        detected = getattr(generation, "language", None) or "und"
        if getattr(generation, "is_multilingual", None) is False:
            detected = "en"
        prefix_length = 0
        for token in tokens:
            if token not in prompt_ids:
                break
            detected = languages.get(token, detected)
            prefix_length += 1
        text = processor.decode(tokens[prefix_length:], skip_special_tokens=True)
        respond({"type": "transcript", "text": text, "language": detected})


def main():
    output = sys.stdout

    def respond(message):
        print(json.dumps(message, ensure_ascii=True), file=output, flush=True)

    try:
        with contextlib.redirect_stdout(sys.stderr):
            recognize(Path(sys.argv[1]), sys.argv[2], int(sys.argv[3]), respond)
    except Exception as error:
        respond({"type": "error", "message": f"{type(error).__name__}: {str(error)[:2048]}"})
        sys.exit(1)


if __name__ == "__main__":
    main()
