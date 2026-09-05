use clap::{CommandFactory, Parser};
use nsfwrs::{Device, ModelType, NsfwDetector};

#[derive(Parser)]
#[command(name = "nsfwrs", version, about = "NSFW content detection for images and videos")]
struct Cli {
    /// Image or video file path
    #[arg(value_name = "FILE")]
    file: Option<String>,

    /// Image or video file path
    #[arg(long)]
    input: Option<String>,

    /// Model type: d (default), m2, i3
    #[arg(short = 't', long = "type", default_value = "d")]
    model_type: String,

    /// Custom model file path (overrides --type)
    #[arg(short, long)]
    model: Option<String>,

    /// Inference device: auto, cpu, cuda, tensorrt, dml, coreml, openvino
    #[arg(long, default_value = "auto")]
    device: String,

    /// Video sample rate (0-1), default 0.1
    #[arg(short = 's', long = "sample-rate", default_value_t = 0.1)]
    sample_rate: f64,

    /// Max frames to process for video, default 100
    #[arg(short = 'f', long = "max-frames", default_value_t = 100)]
    max_frames: usize,

    /// Enable Web API service
    #[arg(short = 'w', long)]
    web: bool,

    /// API server host
    #[arg(long, default_value = "0.0.0.0")]
    host: String,

    /// API server port
    #[arg(long, default_value_t = 8000)]
    port: u16,
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();

    let mt = match ModelType::from_str(&cli.model_type) {
        Ok(mt) => mt,
        Err(e) => {
            eprintln!("Error: {}", e);
            std::process::exit(1);
        }
    };
    let device = Device::from_str(&cli.device);

    if cli.web {
        if let Some(model) = &cli.model {
            std::env::set_var("NSFWARS_ONNX_MODEL", model);
        }
        std::env::set_var("NSFWARS_MODEL_TYPE", mt.to_string());
        if let Err(e) = nsfwrs_api::run_server(
            &cli.host,
            cli.port,
            cli.model.as_deref(),
            mt,
            device,
        )
        .await
        {
            eprintln!("Error: {}", e);
            std::process::exit(1);
        }
        return;
    }

    let Some(input) = cli.input.or(cli.file) else {
        let _ = Cli::command().print_help();
        return;
    };
    if !std::path::Path::new(&input).exists() {
        eprintln!("Error: 文件不存在: {}", input);
        std::process::exit(1);
    }

    let detector = match NsfwDetector::new(cli.model.as_deref(), mt, device) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("Error initializing detector: {}", e);
            std::process::exit(1);
        }
    };

    let ext = std::path::Path::new(&input)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    let video_exts = ["mp4", "avi", "mov", "mkv", "wmv", "flv", "webm"];

    if video_exts.contains(&ext.as_str()) {
        match detector.predict_video(&input, cli.sample_rate, Some(cli.max_frames)) {
            Ok(r) => println!("{}", serde_json::to_string_pretty(&r).unwrap()),
            Err(e) => {
                eprintln!("Error: {}", e);
                std::process::exit(1);
            }
        }
    } else {
        match detector.predict_image(&input) {
            Ok(r) => println!("{}", serde_json::to_string_pretty(&r).unwrap()),
            Err(e) => {
                eprintln!("Error: {}", e);
                std::process::exit(1);
            }
        }
    }
}
