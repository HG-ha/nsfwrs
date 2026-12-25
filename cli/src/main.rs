use clap::{CommandFactory, Parser};
use nsfwrs::{Device, ModelType, NsfwDetector, VideoOptions};

#[derive(Parser)]
#[command(name = "nsfwrs", version, about = "NSFW content detection for images and videos")]
struct Cli {
    /// Image or video file path
    #[arg(value_name = "FILE")]
    file: Option<String>,

    /// Image or video file path
    #[arg(long)]
    input: Option<String>,

    /// Model type: d, m2, i3, marqo, freepik
    #[arg(short = 't', long = "type")]
    model_type: Option<String>,

    /// Custom model file path (overrides --type)
    #[arg(short, long)]
    model: Option<String>,

    /// Optional JSON model manifest (overrides built-in preprocessing/labels)
    #[arg(long)]
    manifest: Option<String>,

    /// Inference device: auto, cpu, cuda, tensorrt, dml, coreml, openvino
    #[arg(long)]
    device: Option<String>,

    /// Video sample rate (0-1), default 0.1
    #[arg(short = 's', long = "sample-rate", default_value_t = 0.1)]
    sample_rate: f64,

    /// Target video sampling FPS (overrides --sample-rate)
    #[arg(long)]
    fps: Option<f64>,

    /// Max frames to process across the full video duration, default 100
    #[arg(short = 'f', long = "max-frames", default_value_t = 100)]
    max_frames: usize,

    /// Optional scene-change threshold (0-1, e.g. 0.35) to catch abrupt edits
    #[arg(long)]
    scene_threshold: Option<f64>,

    /// Micro-batch size for video/tiles/batch calls
    #[arg(long)]
    batch_size: Option<usize>,

    /// Disable adaptive image tiling for tall screenshots/collages
    #[arg(long)]
    no_tiling: bool,

    /// Strict offline mode: forbid all outbound network calls
    #[arg(long)]
    offline: bool,

    /// Print structured v2 result (risk_score, decision, tiles_checked)
    #[arg(long)]
    v2: bool,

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

fn main() {
    let cli = Cli::parse();

    // Configure runtime env vars single-threaded before building the Tokio runtime.
    if cli.offline {
        std::env::set_var("NSFWRS_OFFLINE", "1");
    }
    if cli.no_tiling {
        std::env::set_var("NSFWRS_TILING", "0");
    }
    if let Some(bs) = cli.batch_size {
        if bs > 0 {
            std::env::set_var("NSFWRS_BATCH_SIZE", bs.to_string());
        }
    }

    let model_type_str = cli
        .model_type
        .or_else(|| {
            ["NSFWRS_MODEL_TYPE", "NSFWARS_MODEL_TYPE", "NSFWPY_MODEL_TYPE"]
                .iter()
                .find_map(|k| std::env::var(k).ok())
        })
        .unwrap_or_else(|| "d".into());
    let mt = match ModelType::from_str(&model_type_str) {
        Ok(mt) => mt,
        Err(e) => {
            eprintln!("Error: {}", e);
            std::process::exit(1);
        }
    };
    let device_str = cli
        .device
        .or_else(|| {
            ["NSFWRS_DEVICE", "NSFWARS_DEVICE", "NSFWPY_DEVICE"]
                .iter()
                .find_map(|k| std::env::var(k).ok())
        })
        .unwrap_or_else(|| "auto".into());
    let device = Device::from_str(&device_str);

    if cli.web {
        let rt = tokio::runtime::Runtime::new().expect("failed to build Tokio runtime");
        let res = rt.block_on(nsfwrs_api::run_server_with_manifest(
            &cli.host,
            cli.port,
            cli.model.as_deref(),
            mt,
            device,
            cli.manifest.as_deref(),
        ));
        if let Err(e) = res {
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

    let detector = match NsfwDetector::new_with_manifest(
        cli.model.as_deref(),
        mt,
        device,
        cli.manifest.as_deref(),
    ) {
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
        let defaults = VideoOptions::default();
        let opts = VideoOptions {
            sample_rate: cli.sample_rate,
            target_fps: cli.fps,
            max_frames: Some(cli.max_frames),
            scene_threshold: cli.scene_threshold,
            batch_size: cli.batch_size.unwrap_or(defaults.batch_size),
            ..defaults
        };
        match detector.predict_video_with_options(&input, &opts) {
            Ok(r) => print_json(serde_json::to_string_pretty(&r)),
            Err(e) => {
                eprintln!("Error: {}", e);
                std::process::exit(1);
            }
        }
    } else if cli.v2 {
        match std::fs::read(&input)
            .map_err(nsfwrs::NsfwError::from)
            .and_then(|b| detector.predict_bytes_detailed(&b, Some(!cli.no_tiling)))
        {
            Ok(r) => print_json(serde_json::to_string_pretty(&r)),
            Err(e) => {
                eprintln!("Error: {}", e);
                std::process::exit(1);
            }
        }
    } else {
        match detector.predict_image(&input) {
            Ok(r) => print_json(serde_json::to_string_pretty(&r)),
            Err(e) => {
                eprintln!("Error: {}", e);
                std::process::exit(1);
            }
        }
    }
}

fn print_json(res: Result<String, serde_json::Error>) {
    match res {
        Ok(s) => println!("{}", s),
        Err(e) => {
            eprintln!("Error serializing JSON output: {}", e);
            std::process::exit(1);
        }
    }
}
