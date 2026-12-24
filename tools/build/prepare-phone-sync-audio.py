"""Encode the locked public speech corpus for the default desktop sync test."""
import argparse
import hashlib
import json
from pathlib import Path

import soundfile as sf


ROOT = Path(__file__).resolve().parents[2]


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def prepare(destination):
    locked = json.loads((ROOT / 'artifacts/speech/asr-selection.json').read_text(encoding='utf-8'))['samples']
    chosen = locked[:10] + locked[-10:]
    if len({sample['id'] for sample in chosen}) != 20:
        raise ValueError('The locked corpus must contain twenty distinct selected recordings')
    destination.mkdir(parents=True, exist_ok=False)
    rows = []
    for index, sample in enumerate(chosen):
        original = ROOT / sample['audio_path']
        original_hash = digest(original)
        if original_hash != sample['audio_sha256']:
            raise ValueError('The original recording differs from its source lock')
        audio, sample_rate = sf.read(original, dtype='float32')
        if sample_rate != 16000 or audio.ndim != 1:
            raise ValueError('Expected the locked mono 16 kHz recording')
        audio = audio[:18 * sample_rate]
        output = destination / f'{index:02d}.ogg'
        sf.write(output, audio, sample_rate, format='OGG', subtype='OPUS')
        verified, decoded_rate = sf.read(output)
        if len(verified) * sample_rate != len(audio) * decoded_rate:
            raise ValueError('Opus frame duration did not survive independent readback')
        rows.append({
            'id': sample['id'], 'audio_file': output.name, 'samples': len(audio),
            'source_sha256': original_hash, 'ogg_sha256': digest(output),
            'ogg_bytes': output.stat().st_size,
        })
    (destination / 'manifest.json').write_text(json.dumps(rows, indent=2, ensure_ascii=False) + '\n', encoding='utf-8')
    return {'fixtures': len(rows), 'seconds': sum(row['samples'] for row in rows) / 16000,
            'ogg_bytes': sum(row['ogg_bytes'] for row in rows)}


if __name__ == '__main__':
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('destination', type=Path)
    print(json.dumps(prepare(cli.parse_args().destination)))
