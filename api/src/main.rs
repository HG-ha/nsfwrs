use nsfwrs::{Device, ModelType};

fn env_first(keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|k| std::env::var(k).ok())
}

#[tokio::main]
async fn main() {
    let host = env_first(&["NSFWRS_HOST", "NSFWARS_HOST", "NSFWPY_HOST"])
        .unwrap_or_else(|| "0.0.0.0".into());
    let port: u16 = env_first(&["NSFWRS_PORT", "NSFWARS_PORT", "NSFWPY_PORT"])
        .and_then(|v| v.parse().ok())
        .unwrap_or(8000);

    let model_type = env_first(&["NSFWRS_MODEL_TYPE", "NSFWARS_MODEL_TYPE", "NSFWPY_MODEL_TYPE"])
        .and_then(|v| ModelType::from_str(&v).ok())
        .unwrap_or(ModelType::D);

    let model_path = env_first(&["NSFWRS_ONNX_MODEL", "NSFWARS_ONNX_MODEL", "NSFWPY_ONNX_MODEL"]);
    let manifest_path = env_first(&["NSFWRS_MANIFEST", "NSFWARS_MANIFEST"]);
    let device = env_first(&["NSFWRS_DEVICE", "NSFWARS_DEVICE", "NSFWPY_DEVICE"])
        .map(|v| Device::from_str(&v))
        .unwrap_or(Device::Auto);

    if let Err(e) = nsfwrs_api::run_server_with_manifest(
        &host,
        port,
        model_path.as_deref(),
        model_type,
        device,
        manifest_path.as_deref(),
    )
    .await
    {
        eprintln!("Error: {}", e);
        std::process::exit(1);
    }
}
