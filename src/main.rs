use anyhow::Context as _;
use etcetera::base_strategy::{BaseStrategy, choose_base_strategy};
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};
use xshell::{Shell, cmd};

use scls_core::snippets::config::{load_snippets, load_unicode_input_from_path};
use scls_core::snippets::external::ExternalSnippets;
use scls_lsp::server;

struct StartOptions {
    pub home_dir: String,
    pub external_snippets_config_path: std::path::PathBuf,
    pub snippets_path: std::path::PathBuf,
    pub unicode_input_path: std::path::PathBuf,
}

async fn serve(start_options: &StartOptions) -> anyhow::Result<()> {
    let _guard = if let Ok(log_file) = &std::env::var("LOG_FILE") {
        let log_file = std::path::Path::new(log_file);
        let file_appender = tracing_appender::rolling::RollingFileAppender::builder()
            .rotation(tracing_appender::rolling::Rotation::NEVER)
            .filename_prefix(
                log_file
                    .file_name()
                    .and_then(|name| name.to_str())
                    .context("LOG_FILE must have a file name")?,
            )
            .build(
                log_file
                    .parent()
                    .context("LOG_FILE must have a parent path")?,
            )
            .context("Failed to open LOG_FILE")?;
        let (non_blocking, guard) = tracing_appender::non_blocking(file_appender);
        tracing_subscriber::registry()
            .with(tracing_subscriber::EnvFilter::new(
                std::env::var("RUST_LOG").unwrap_or_else(|_| {
                    "info,simple-completion-language-server=info,scls_core=info,scls_lsp=info"
                        .into()
                }),
            ))
            .with(tracing_subscriber::fmt::layer().with_writer(non_blocking))
            .init();
        Some(guard)
    } else {
        None
    };

    let stdin = tokio::io::stdin();
    let stdout = tokio::io::stdout();

    let snippets = load_snippets(
        &start_options.snippets_path,
        &start_options.external_snippets_config_path,
    )
    .unwrap_or_else(|e| {
        tracing::error!("On read snippets: {e}");
        Vec::new()
    });

    let unicode_input = load_unicode_input_from_path(&start_options.unicode_input_path)
        .unwrap_or_else(|e| {
            tracing::error!("On read 'unicode input' config: {e}");
            Vec::new()
        });

    server::start(
        stdin,
        stdout,
        snippets,
        unicode_input,
        start_options.home_dir.clone(),
    )
    .await;
    Ok(())
}

fn help() {
    println!(
        "usage:
simple-completion-language-server fetch-external-snippets
    Fetch external snippets (git clone or git pull).

simple-completion-language-server validate-snippets
    Read all snippets to ensure correctness.

simple-completion-language-server validate-unicode-input
    Read all unicode-input to ensure correctness.

simple-completion-language-server
    Start language server protocol on stdin+stdout."
    );
}

fn fetch_external_snippets(start_options: &StartOptions) -> anyhow::Result<()> {
    tracing::info!(
        "Try read config from: {:?}",
        start_options.external_snippets_config_path
    );

    let path = std::path::Path::new(&start_options.external_snippets_config_path);

    if !path.exists() {
        return Ok(());
    }

    let Some(base_path) = path.parent() else {
        anyhow::bail!("Failed to get base path")
    };

    let base_path = base_path.join("external-snippets");

    let content = std::fs::read_to_string(path)?;

    let sources = toml::from_str::<ExternalSnippets>(&content)
        .map(|sc| sc.sources)
        .map_err(|e| anyhow::anyhow!(e))?;

    let sh = Shell::new()?;
    for source in sources {
        let git_repo = &source.git;
        let destination_path = base_path.join(source.destination_path()?);

        // TODO don't fetch full history?
        if destination_path.exists() {
            sh.change_dir(&destination_path);
            tracing::info!("Try update: {:?}", destination_path);
            cmd!(sh, "git pull --rebase").run()?;
        } else {
            tracing::info!("Try clone {} to {:?}", git_repo, destination_path);
            sh.create_dir(&destination_path)?;
            cmd!(sh, "git clone {git_repo} {destination_path}").run()?;
        }
    }

    Ok(())
}

fn validate_snippets(start_options: &StartOptions) -> anyhow::Result<()> {
    let snippets = load_snippets(
        &start_options.snippets_path,
        &start_options.external_snippets_config_path,
    )?;
    tracing::info!("Successful. Total: {}", snippets.len());
    Ok(())
}

fn validate_unicode_input(start_options: &StartOptions) -> anyhow::Result<()> {
    let unicode_input = load_unicode_input_from_path(&start_options.unicode_input_path)?;
    tracing::info!("Successful. Total: {}", unicode_input.len());
    Ok(())
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();

    let strategy = choose_base_strategy().context("Unable to find the config directory")?;
    let mut config_dir = strategy.config_dir();
    let config_subdirectory_name =
        std::env::var("SCLS_CONFIG_SUBDIRECTORY").unwrap_or_else(|_| "helix".to_owned());
    config_dir.push(config_subdirectory_name);

    let start_options = StartOptions {
        home_dir: etcetera::home_dir()
            .context("Unable to get home directory")?
            .to_str()
            .context("Home directory is not valid UTF-8")?
            .to_string(),
        snippets_path: std::env::var("SNIPPETS_PATH").map_or_else(
            |_| {
                let mut filepath = config_dir.clone();
                filepath.push("snippets");
                filepath
            },
            std::path::PathBuf::from,
        ),
        external_snippets_config_path: std::env::var("EXTERNAL_SNIPPETS_CONFIG").map_or_else(
            |_| {
                let mut filepath = config_dir.clone();
                filepath.push("external-snippets.toml");
                filepath
            },
            std::path::PathBuf::from,
        ),
        unicode_input_path: std::env::var("UNICODE_INPUT_PATH").map_or_else(
            |_| {
                let mut filepath = config_dir.clone();
                filepath.push("unicode-input");
                filepath
            },
            std::path::PathBuf::from,
        ),
    };

    match args.len() {
        2.. => {
            tracing_subscriber::registry()
                .with(tracing_subscriber::EnvFilter::new(
                    std::env::var("RUST_LOG")
                        .unwrap_or_else(|_| "info,simple-completion-language-server=info,scls_core=info,scls_lsp=info".into()),
                ))
                .with(tracing_subscriber::fmt::layer())
                .init();

            let cmd = args[1].as_str();

            if cmd.contains("-h") || cmd.contains("help") {
                help();
                return Ok(());
            }

            match cmd {
                "fetch-external-snippets" => fetch_external_snippets(&start_options)
                    .context("Failed to fetch external snippets")?,
                "validate-snippets" => {
                    validate_snippets(&start_options).context("Failed to validate snippets")?;
                }
                "validate-unicode-input" => validate_unicode_input(&start_options)
                    .context("Failed to validate unicode input config")?,
                _ => help(),
            }
        }
        _ => serve(&start_options).await?,
    }
    Ok(())
}
