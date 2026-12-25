use anyhow::{Result, bail};

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("run") => quel_studio::cli::run_launch_pack_cmd(&args[1..]).await,
        Some("mcp") => {
            if args.iter().any(|a| a == "--help" || a == "-h") {
                println!("{}", quel_studio::cli::usage());
                return Ok(());
            }
            let idle = quel_studio::cli::parse_idle_exit(&args[1..])?;
            quel_studio::mcp::run_mcp(idle).await
        }
        Some("modes") => quel_studio::cli::modes_cmd(),
        Some("video") => quel_studio::cli::video_cmd(&args[1..]).await,
        Some("image") => quel_studio::cli::image_cmd(&args[1..]).await,
        Some("--help") | Some("-h") | None => {
            println!("{}", quel_studio::cli::usage());
            Ok(())
        }
        Some(other) => bail!("unknown command `{other}`\n\n{}", quel_studio::cli::usage()),
    }
}
