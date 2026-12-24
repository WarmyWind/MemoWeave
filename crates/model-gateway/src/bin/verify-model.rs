use memoweave_model_gateway::ModelManifest;
fn main() {
    let result = (|| -> Result<serde_json::Value, Box<dyn std::error::Error>> {
        let root = std::path::PathBuf::from(std::env::args().nth(1).ok_or("model root required")?);
        let manifest: ModelManifest =
            serde_json::from_slice(&std::fs::read(root.join("manifest.json"))?)?;
        let paths = manifest.verify_files(&root)?;
        Ok(
            serde_json::json!({"ready_files":true,"name":manifest.name,"capability":manifest.capability,"identity":manifest.identity()?,"verified_files":paths.len()}),
        )
    })();
    match result {
        Ok(value) => println!("{value}"),
        Err(error) => {
            println!(
                "{}",
                serde_json::json!({"ready_files":false,"error":error.to_string()})
            );
            std::process::exit(1);
        }
    }
}
