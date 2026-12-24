"""The additive live-loopback kind uses existing audio consumers; its permission remains distinct."""
from pathlib import Path
root = Path(__file__).resolve().parents[2]
files = ['ingestion/src/duplicates.rs', 'ingestion/src/source_store.rs',
         'identity/src/embedder.rs', 'reporting/src/fact_sheet.rs',
         'understanding/src/outcomes.rs', 'understanding/src/episodes.rs',
         'speech/src/revisions.rs', 'tasks/src/upsert.rs']
for relative in files:
    path = root / 'crates' / relative
    text = path.read_text(encoding='utf8')
    text = text.replace('SourceKind::Microphone | SourceKind::ImportedAudio',
                        'SourceKind::Microphone | SourceKind::SystemAudio | SourceKind::ImportedAudio')
    text = text.replace('SourceKind::ImportedAudio | SourceKind::Microphone',
                        'SourceKind::ImportedAudio | SourceKind::Microphone | SourceKind::SystemAudio')
    path.write_text(text, encoding='utf8')
