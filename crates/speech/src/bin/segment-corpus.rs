use memoweave_speech::{Segmenter, VadFrame};
use serde::Deserialize;
#[derive(Deserialize)]
struct Input {
    id: String,
    frames: Vec<VadFrame>,
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let file = std::env::args_os().nth(1).ok_or("fixture path required")?;
    let input: Vec<Input> = serde_json::from_slice(&std::fs::read(file)?)?;
    let mut results = vec![];
    for row in input {
        let mut segmenter = Segmenter::default();
        let mut segments = vec![];
        for frame in row.frames {
            segments.extend(segmenter.push(frame)?)
        }
        segments.extend(segmenter.finish()?);
        results.push(serde_json::json!({"id":row.id,"segments":segments}));
    }
    println!("{}", serde_json::to_string(&results)?);
    Ok(())
}
