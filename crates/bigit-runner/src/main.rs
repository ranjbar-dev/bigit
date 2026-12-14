#![forbid(unsafe_code)]

use anyhow::{Context, bail};
use bigit_runner::client::Client;
use bigit_runner::config::{
    self, Config, DEFAULT_CONFIG_PATH, DockerConfig, ExecutorKind, LogFormat, RunnerConfig,
    ShellConfig, write_private_file,
};
use bigit_runner::executor::{architecture, platform};
use bigit_runner::protocol::RegisterRequest;
use bigit_runner::runner::{self, Shutdown, Tuning};
use bigit_runner::secret::Secret;
use clap::{Parser, Subcommand};
use std::io::IsTerminal;
use std::path::{Path, PathBuf};

/// BiGit CI runner.
#[derive(Parser)]
#[command(name = "bigit-runner", version)]
struct Cli {
    /// Configuration file.
    #[arg(long, global = true, default_value = DEFAULT_CONFIG_PATH, env = "BIGIT_RUNNER_CONFIG")]
    config: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Register a new runner with BiGit and add it to the configuration.
    Register(Box<RegisterArgs>),
    /// Run the runner daemon.
    Run,
    /// Check that the configured runner tokens are accepted by the server.
    Verify {
        /// Only this runner.
        #[arg(long)]
        name: Option<String>,
    },
    /// Delete a runner on the server and remove it from the configuration.
    Unregister {
        #[arg(long)]
        name: String,
    },
    /// Internal: job helper inside the helper container (reads a request on stdin).
    #[command(hide = true)]
    Helper,
    /// Internal: the AI agent job's helper (clone and push; reads a request on stdin).
    #[command(hide = true)]
    AgentHelper,
    /// Internal: the AI agent job's egress proxy (CONNECT to allowlisted hosts only).
    #[command(hide = true)]
    EgressProxy {
        #[arg(long)]
        listen: String,
        /// `host:port`, repeatable.
        #[arg(long)]
        allow: Vec<String>,
        /// `host:port` that may resolve to a private address, repeatable.
        #[arg(long)]
        allow_private: Vec<String>,
        /// Also serve the credential gateway here; its configuration (one JSON line) is
        /// read from stdin, and the gateway stops serving when stdin closes.
        #[arg(long)]
        gateway_listen: Option<String>,
    },
    /// Development and tests only: a stand-in for the AI CLIs inside the agent sandbox.
    /// It never contacts an AI provider.
    #[command(hide = true)]
    FakeAgent {
        /// URLs to try to reach (directly and through the proxy) before answering.
        #[arg(long)]
        probe: Vec<String>,
    },
}

#[derive(clap::Args)]
struct RegisterArgs {
    /// BiGit URL, e.g. https://bigit.nshub.net
    #[arg(long)]
    url: String,
    /// File containing the registration token (bgrt_...). Alternatives: the
    /// BIGIT_REGISTRATION_TOKEN environment variable or an interactive prompt.
    #[arg(long)]
    registration_token_file: Option<PathBuf>,
    /// Not accepted: tokens on the command line leak through `ps` and shell history.
    #[arg(long, hide = true)]
    registration_token: Option<String>,
    #[arg(long, default_value = "docker")]
    executor: ExecutorKind,
    /// Runner description shown in BiGit (also the default name).
    #[arg(long)]
    description: Option<String>,
    /// Name of the `[[runners]]` entry ([A-Za-z0-9_.-]).
    #[arg(long)]
    name: Option<String>,
    /// Comma-separated tags.
    #[arg(long, value_delimiter = ',')]
    tags: Vec<String>,
    #[arg(long)]
    run_untagged: bool,
    /// Where to store the runner token (default: next to the config file).
    #[arg(long)]
    token_file: Option<PathBuf>,
    /// Extra CA bundle for the server certificate.
    #[arg(long)]
    tls_ca_file: Option<PathBuf>,
    /// Docker: default job image.
    #[arg(long)]
    docker_image: Option<String>,
    /// Docker: helper image.
    #[arg(long)]
    helper_image: Option<String>,
    /// Docker: daemon address, e.g. unix:///run/user/1001/docker.sock (default:
    /// DOCKER_HOST or the platform socket).
    #[arg(long)]
    docker_host: Option<String>,
    /// Docker: URL the helper container uses to reach BiGit when it differs from --url.
    #[arg(long)]
    helper_server_url: Option<String>,
    /// Docker: comma-separated extra /etc/hosts entries for job containers (name:ip).
    #[arg(long, value_delimiter = ',')]
    extra_hosts: Vec<String>,
    /// Maximum number of jobs the runner process runs at once (`concurrent`); only
    /// set when the configuration file is created.
    #[arg(long)]
    concurrent: Option<u32>,
    /// Shell executor: confirm that only trusted projects will use this runner.
    #[arg(long)]
    trusted_projects_only: bool,
    /// Builds directory.
    #[arg(long)]
    builds_dir: Option<String>,
    /// Agent: file (mode 600) with an Anthropic API key (enables `claude`). The key
    /// stays in the runner's credential gateway, never in the sandbox.
    #[arg(long)]
    anthropic_api_key_file: Option<PathBuf>,
    /// Agent: file (mode 600) with a `claude setup-token` OAuth token (enables `claude`).
    #[arg(long)]
    claude_oauth_token_file: Option<PathBuf>,
    /// Agent: file (mode 600) with an OpenAI API key (enables `codex`).
    #[arg(long)]
    openai_api_key_file: Option<PathBuf>,
}

fn init_logging(format: LogFormat, level: Option<&str>) {
    let filter = std::env::var("RUST_LOG")
        .ok()
        .or_else(|| level.map(str::to_owned))
        .unwrap_or_else(|| "info".to_owned());
    let filter = tracing_subscriber::EnvFilter::try_new(filter)
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let builder = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .with_writer(std::io::stderr);
    match format {
        LogFormat::Json => builder.json().init(),
        LogFormat::Text => builder.init(),
    }
}

fn main() -> std::process::ExitCode {
    let cli = Cli::parse();
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("bigit-runner: cannot start the runtime: {e}");
            return std::process::ExitCode::FAILURE;
        }
    };
    if matches!(cli.command, Command::Helper) {
        // stdout belongs to the job trace here: no logging setup.
        let code = rt.block_on(bigit_runner::helper::main_from_stdin());
        return std::process::ExitCode::from(u8::try_from(code).unwrap_or(1));
    }
    let code = match &cli.command {
        Command::AgentHelper => Some(rt.block_on(bigit_runner::agent::helper::main_from_stdin())),
        Command::EgressProxy {
            listen,
            allow,
            allow_private,
            gateway_listen,
        } => {
            init_logging(LogFormat::Text, None);
            Some(rt.block_on(bigit_runner::agent::proxy::main(
                listen,
                allow,
                allow_private,
                gateway_listen.as_deref(),
            )))
        }
        Command::FakeAgent { probe } => {
            let paths = bigit_runner::agent::fake::Paths {
                context: Path::new("/context"),
                output: Path::new("/output"),
                work: Path::new("/work"),
            };
            Some(rt.block_on(bigit_runner::agent::fake::run(&paths, probe)))
        }
        _ => None,
    };
    if let Some(code) = code {
        return std::process::ExitCode::from(u8::try_from(code).unwrap_or(1));
    }
    match rt.block_on(dispatch(cli)) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("bigit-runner: {e:#}");
            std::process::ExitCode::FAILURE
        }
    }
}

async fn dispatch(cli: Cli) -> anyhow::Result<()> {
    match cli.command {
        Command::Register(args) => {
            init_logging(LogFormat::Text, None);
            register(&cli.config, *args).await
        }
        Command::Run => {
            let cfg = Config::load(&cli.config)?;
            init_logging(cfg.log_format, cfg.log_level.as_deref());
            let shutdown = Shutdown::default();
            spawn_signal_handler(shutdown.clone());
            runner::run(cfg, shutdown, Tuning::default()).await
        }
        Command::Verify { name } => {
            let cfg = Config::load(&cli.config)?;
            init_logging(LogFormat::Text, cfg.log_level.as_deref());
            verify(&cfg, name.as_deref()).await
        }
        Command::Unregister { name } => {
            let cfg = Config::load(&cli.config)?;
            init_logging(LogFormat::Text, cfg.log_level.as_deref());
            unregister(&cli.config, cfg, &name).await
        }
        Command::Helper
        | Command::AgentHelper
        | Command::EgressProxy { .. }
        | Command::FakeAgent { .. } => unreachable!("handled in main"),
    }
}

/// First SIGTERM/SIGINT: stop taking jobs and wait for running ones.
/// SIGQUIT or a second signal: cancel running jobs (they still clean up).
/// Third signal: exit immediately (leftovers are swept on the next start).
fn spawn_signal_handler(shutdown: Shutdown) {
    tokio::spawn(async move {
        let mut count = 0u32;
        loop {
            let force = wait_signal().await;
            count += 1;
            shutdown.graceful.cancel();
            if force || count >= 2 {
                shutdown.force.cancel();
            }
            if count >= 3 {
                eprintln!("bigit-runner: exiting immediately");
                std::process::exit(130);
            }
            if force || count >= 2 {
                tracing::warn!("forced shutdown requested");
            } else {
                tracing::info!(
                    "graceful shutdown requested; send the signal again to cancel running jobs"
                );
            }
        }
    });
}

/// Waits for a shutdown signal; returns true for a forcing signal (SIGQUIT).
#[cfg(unix)]
async fn wait_signal() -> bool {
    use tokio::signal::unix::{SignalKind, signal};
    let (Ok(mut term), Ok(mut int), Ok(mut quit)) = (
        signal(SignalKind::terminate()),
        signal(SignalKind::interrupt()),
        signal(SignalKind::quit()),
    ) else {
        std::future::pending::<()>().await;
        return false;
    };
    tokio::select! {
        _ = term.recv() => false,
        _ = int.recv() => false,
        _ = quit.recv() => true,
    }
}

#[cfg(not(unix))]
async fn wait_signal() -> bool {
    let _ = tokio::signal::ctrl_c().await;
    false
}

fn read_registration_token(args: &RegisterArgs) -> anyhow::Result<Secret> {
    if args.registration_token.is_some() {
        bail!(
            "--registration-token is not accepted because command lines are visible to other users; use --registration-token-file, the BIGIT_REGISTRATION_TOKEN environment variable or the interactive prompt"
        );
    }
    let raw = if let Some(path) = &args.registration_token_file {
        std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?
    } else if let Ok(v) = std::env::var("BIGIT_REGISTRATION_TOKEN") {
        v
    } else if std::io::stdin().is_terminal() {
        rpassword::prompt_password("Registration token: ")?
    } else {
        bail!("no registration token: use --registration-token-file or BIGIT_REGISTRATION_TOKEN");
    };
    let token = raw.trim();
    if token.is_empty() || token.chars().any(char::is_whitespace) {
        bail!("the registration token is empty or malformed");
    }
    if !token.starts_with("bgrt_") {
        eprintln!("warning: registration tokens normally start with `bgrt_`");
    }
    Ok(Secret::new(token))
}

async fn register(config_path: &Path, args: RegisterArgs) -> anyhow::Result<()> {
    let mut cfg = if config_path.exists() {
        if args.concurrent.is_some() {
            bail!(
                "--concurrent only applies to a new configuration file; edit `concurrent` instead"
            );
        }
        Config::load(config_path)?
    } else {
        Config {
            concurrent: args.concurrent.unwrap_or(Config::default().concurrent),
            ..Config::default()
        }
    };
    cfg.validate()?;
    config::validate_server_url(&args.url)?;
    let description = args
        .description
        .clone()
        .unwrap_or_else(|| hostname_or("bigit-runner"));
    let name = args.name.clone().unwrap_or_else(|| {
        description
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                    c
                } else {
                    '-'
                }
            })
            .collect()
    });
    if !config::valid_name(&name) {
        bail!("runner name `{name}` is invalid; pass --name");
    }
    if cfg.runners.iter().any(|r| r.name == name) {
        bail!("a runner named `{name}` is already configured");
    }
    let config_dir = config_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let token_file = args
        .token_file
        .clone()
        .unwrap_or_else(|| config_dir.join(format!("{name}.token")));
    let token_file = if token_file.is_absolute() {
        token_file
    } else {
        std::env::current_dir()?.join(token_file)
    };
    let mut entry = RunnerConfig {
        name: name.clone(),
        url: args.url.trim_end_matches('/').to_owned(),
        token_file: token_file.clone(),
        tls_ca_file: args.tls_ca_file.clone(),
        executor: args.executor,
        builds_dir: args.builds_dir.clone(),
        max_job_timeout: None,
        trace_limit: "16m".parse().map_err(anyhow::Error::msg)?,
        max_artifact_size: "1g".parse().map_err(anyhow::Error::msg)?,
        max_extract_size: "4g".parse().map_err(anyhow::Error::msg)?,
        docker: None,
        shell: None,
        agent: None,
    };
    match args.executor {
        ExecutorKind::Docker | ExecutorKind::Agent => {
            let mut d = DockerConfig::default();
            if let Some(i) = &args.docker_image {
                d.default_image = i.clone();
            }
            if let Some(i) = &args.helper_image {
                d.helper_image = i.clone();
            }
            d.host = args.docker_host.clone();
            d.helper_server_url = args
                .helper_server_url
                .as_deref()
                .map(|u| u.trim_end_matches('/').to_owned());
            d.extra_hosts = args
                .extra_hosts
                .iter()
                .map(|h| h.trim().to_owned())
                .filter(|h| !h.is_empty())
                .collect();
            entry.docker = Some(d);
            if args.executor == ExecutorKind::Agent {
                let mut backends = Vec::new();
                if args.anthropic_api_key_file.is_some() || args.claude_oauth_token_file.is_some() {
                    backends.push("claude".to_owned());
                }
                if args.openai_api_key_file.is_some() {
                    backends.push("codex".to_owned());
                }
                if backends.is_empty() {
                    bail!(
                        "the agent executor needs --anthropic-api-key-file or --claude-oauth-token-file, and/or --openai-api-key-file"
                    );
                }
                entry.agent = Some(bigit_runner::config::AgentConfig {
                    backends,
                    anthropic_api_key_file: args.anthropic_api_key_file.clone(),
                    claude_oauth_token_file: args.claude_oauth_token_file.clone(),
                    openai_api_key_file: args.openai_api_key_file.clone(),
                    ..Default::default()
                });
            }
        }
        _ if args.docker_host.is_some()
            || args.helper_server_url.is_some()
            || !args.extra_hosts.is_empty() =>
        {
            bail!(
                "--docker-host, --helper-server-url and --extra-hosts apply to the docker executor only"
            );
        }
        ExecutorKind::Shell => {
            entry.shell = Some(ShellConfig {
                trusted_projects_only: args.trusted_projects_only,
                shell: None,
            });
        }
    }
    // Validate before talking to the server so a bad setup does not leave a
    // registered but unusable runner behind.
    entry.validate()?;
    let registration_token = read_registration_token(&args)?;
    let ca = entry.read_ca()?;
    let client = Client::new(&entry.url, ca.as_deref())?;
    let resp = client
        .register(&RegisterRequest {
            registration_token,
            description,
            tags: args
                .tags
                .iter()
                .map(|t| t.trim().to_owned())
                .filter(|t| !t.is_empty())
                .collect(),
            run_untagged: args.run_untagged,
            executors: vec![args.executor.as_str().to_owned()],
            max_concurrent: cfg.concurrent,
            version: env!("CARGO_PKG_VERSION").to_owned(),
            platform: platform().to_owned(),
            architecture: architecture().to_owned(),
        })
        .await
        .context("registration failed")?;
    write_private_file(&token_file, format!("{}\n", resp.token.expose()).as_bytes())
        .with_context(|| format!("cannot write {}", token_file.display()))?;
    cfg.runners.push(entry);
    cfg.validate()?;
    write_private_file(config_path, cfg.to_toml()?.as_bytes())
        .with_context(|| format!("cannot write {}", config_path.display()))?;
    println!(
        "Runner `{name}` registered (id {}). Token stored in {}; configuration written to {}.",
        resp.id,
        token_file.display(),
        config_path.display()
    );
    Ok(())
}

fn hostname_or(default: &str) -> String {
    std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .ok()
        .filter(|h| !h.trim().is_empty())
        .unwrap_or_else(|| default.to_owned())
}

async fn verify(cfg: &Config, only: Option<&str>) -> anyhow::Result<()> {
    let mut failed = 0;
    let mut checked = 0;
    for r in cfg
        .runners
        .iter()
        .filter(|r| only.is_none_or(|n| n == r.name))
    {
        checked += 1;
        let res = async {
            let ca = r.read_ca()?;
            let client = Client::new(&r.url, ca.as_deref())?;
            let token = r.read_token()?;
            client.verify(&token).await?;
            anyhow::Ok(())
        }
        .await;
        match res {
            Ok(()) => println!("{}: ok", r.name),
            Err(e) => {
                failed += 1;
                println!("{}: FAILED: {e:#}", r.name);
            }
        }
    }
    if checked == 0 {
        bail!("no matching runner in the configuration");
    }
    if failed > 0 {
        bail!("{failed} runner(s) failed verification");
    }
    Ok(())
}

async fn unregister(config_path: &Path, mut cfg: Config, name: &str) -> anyhow::Result<()> {
    let Some(idx) = cfg.runners.iter().position(|r| r.name == name) else {
        bail!("no runner named `{name}` in the configuration");
    };
    let r = cfg.runners[idx].clone();
    let ca = r.read_ca()?;
    let client = Client::new(&r.url, ca.as_deref())?;
    let token = r.read_token()?;
    client
        .unregister(&token)
        .await
        .context("unregistering failed")?;
    cfg.runners.remove(idx);
    write_private_file(config_path, cfg.to_toml()?.as_bytes())?;
    let _ = std::fs::remove_file(&r.token_file);
    println!("Runner `{name}` unregistered.");
    Ok(())
}
