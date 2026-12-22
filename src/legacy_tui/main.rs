mod app;
mod clipboard;
mod pool_tracker;
mod pty_manager;
mod theme;
mod ui;

use anyhow::Result;
use app::{App, BackendDispatch};
use crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    Event, MouseButton, MouseEventKind,
};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use quel_core::{
    CliSandbox, ColabStatus, NativeHttpProvider, QuelStore, SecretStore, TailscalePeer,
    Tier1OllamaClient, TurnEvent, WardenRunner, discover_tailscale_linux_peers,
    dispatch_cli_turn_with_mode_and_session, native_http_provider_from_runtime, probe_colab_status,
    stream_native_http_cancellable_with_key, sync_models_for_provider_report_with_secrets,
};
use quel_mux::{CgroupCaps, MemoryPressure, OmarchyStatus, Osc7501State, WorkerPool};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use std::collections::HashMap;
use std::io;
use tokio::sync::mpsc;

/// Core channel messages from quel-core / background agents into the TUI event loop.
#[derive(Debug)]
enum CoreEvent {
    TurnDelta {
        turn_id: u64,
        thread_id: String,
        delta: String,
    },
    ThinkingDelta {
        turn_id: u64,
        thread_id: String,
        text: String,
    },
    ToolStarted {
        turn_id: u64,
        thread_id: String,
        name: String,
        summary: String,
    },
    ToolFinished {
        turn_id: u64,
        thread_id: String,
        name: String,
        ok: bool,
        summary: String,
    },
    ImageGenerated {
        turn_id: u64,
        thread_id: String,
        path: String,
        model: String,
        bytes: usize,
        caption: Option<String>,
    },
    ImageError {
        turn_id: u64,
        thread_id: String,
        message: String,
    },
    TurnFinished {
        turn_id: u64,
        thread_id: String,
        full_text: String,
        model: String,
    },
    TurnCancelled {
        thread_id: String,
    },
    TurnFailed {
        turn_id: u64,
        thread_id: String,
        error: String,
    },
    TurnSpawned {
        turn_id: u64,
        thread_id: String,
        pid: u32,
    },
    WardenEgressBlocked {
        turn_id: u64,
        thread_id: String,
        host: String,
    },
    AskQuestion {
        turn_id: u64,
        thread_id: String,
        card: quel_core::AskQuestionCard,
    },
    SessionId {
        turn_id: u64,
        thread_id: String,
        session_id: String,
    },
    SandboxStatus {
        ready: bool,
    },
    ModelsSynced {
        provider: String,
        request_id: u64,
        models: Vec<String>,
        warning: Option<String>,
        source_summary: String,
    },
    ColabProbed(ColabStatus),
    TailscaleDiscovered(Vec<TailscalePeer>),
    OpenRouterHeadlessRequired {
        auth_url: String,
        verifier: String,
    },
    WranglerAccountDetected(String),
    ProviderKeyRequired {
        provider: quel_core::CloudProviderId,
    },
    CloudKeyStatuses(Vec<quel_core::CloudProviderId>),
    NativeKeysDetected(Vec<String>),
    ClipboardImage(std::path::PathBuf),
    ClipboardText(String),
    StudioAssetsRefreshed(Vec<quel_core::StudioAsset>),
    PoolRssSampled(Vec<(String, f32)>),
    WatchedDownloadImage(std::path::PathBuf),
    StatusToast(String),
}

/// Running backend jobs keyed by `turn_id` (storing `(thread_id, AbortHandle)`), so parallel
/// `@a @b` turns in the same thread never abort each other while `Esc` / `Ctrl+C` can still
/// abort every running turn for a thread (dropping `kill_on_drop` children + process groups).
#[derive(Default)]
struct ActiveJobs(HashMap<u64, (String, tokio::task::AbortHandle)>);

impl ActiveJobs {
    /// Track a job by unique `turn_id`; parallel turns in the same `thread_id` coexist cleanly.
    fn track(&mut self, turn_id: u64, thread_id: String, handle: tokio::task::AbortHandle) {
        self.0.retain(|_, (_, h)| !h.is_finished());
        if let Some((_, old)) = self.0.insert(turn_id, (thread_id, handle)) {
            old.abort();
        }
    }

    fn cancel(&mut self, thread_id: &str) -> bool {
        let matching: Vec<u64> = self
            .0
            .iter()
            .filter_map(|(id, (tid, _))| (tid == thread_id).then_some(*id))
            .collect();
        let mut aborted = false;
        for id in matching {
            if let Some((_, h)) = self.0.remove(&id) {
                h.abort();
                aborted = true;
            }
        }
        aborted
    }
}

/// `BackendDispatch::CancelTurn`: abort the thread's job and confirm with `CoreEvent::TurnCancelled`.
fn handle_cancel_turn(
    jobs: &mut ActiveJobs,
    thread_id: String,
    tx: &mpsc::UnboundedSender<CoreEvent>,
) {
    jobs.cancel(&thread_id);
    let _ = tx.send(CoreEvent::TurnCancelled { thread_id });
}

fn send_models_report(
    tx: &mpsc::UnboundedSender<CoreEvent>,
    provider: String,
    request_id: u64,
    report: quel_core::ModelSyncReport,
) {
    let _ = tx.send(CoreEvent::ModelsSynced {
        provider,
        request_id,
        models: report.models,
        warning: report.warning,
        source_summary: report.source_summary,
    });
}

/// Configured/installed providers to refresh in parallel after startup, `[r]`, or key save.
fn all_syncable_provider_ids(extra: Option<&str>) -> Vec<String> {
    let mut out = Vec::new();
    let mut push = |id: &str| {
        let key = quel_core::canonical_provider_key(id);
        if key != "unknown" && !out.iter().any(|x| x == &key) {
            out.push(key);
        }
    };
    for r in quel_core::probe_local_runtimes() {
        if r.detected {
            push(&r.name);
        }
    }
    let registry = quel_core::load_custom_registry();
    for p in &registry.providers {
        push(&p.id);
    }
    for a in &registry.agents {
        push(&a.id);
    }
    if let Some(extra) = extra {
        push(extra);
    }
    out
}

fn spawn_provider_syncs(
    tx_out: &mpsc::UnboundedSender<CoreEvent>,
    ks: &std::sync::Arc<quel_core::KeychainSecretStore>,
    requests: Vec<(String, u64)>,
) {
    for (provider, request_id) in requests {
        let ks = ks.clone();
        let tx = tx_out.clone();
        tokio::spawn(async move {
            let report =
                sync_models_for_provider_report_with_secrets(&provider, Some(ks.as_ref())).await;
            send_models_report(&tx, provider, request_id, report);
        });
    }
}

fn all_syncable_sync_requests(extra: Option<&str>) -> Vec<(String, u64)> {
    all_syncable_provider_ids(extra)
        .into_iter()
        .map(|provider| (provider, app::next_model_sync_request_id()))
        .collect()
}

/// Run the idle sweep; for workers that just went Cold fire the (Linux cgroup/zram) reclaim hook
/// off-thread and surface its status (or a clear no-op reason) as a toast.
fn run_pool_sweep(app: &mut App, core_tx: &mpsc::UnboundedSender<CoreEvent>) {
    if let Some((cold, caps)) = app.sweep_pool()
        && !cold.is_empty()
    {
        let tx = core_tx.clone();
        tokio::spawn(async move {
            let status = pool_tracker::reclaim_status(caps, cold).await;
            let _ = tx.send(CoreEvent::StatusToast(status));
        });
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    // Hidden mode: in-sandbox Unix-socket bridge for the shared `opencode serve` daemon pool.
    if let Some(code) = quel_core::maybe_run_pool_bridge().await {
        std::process::exit(code);
    }
    let args: Vec<String> = std::env::args().collect();

    // Fast headless smoke verification
    if args.iter().any(|a| a == "--render-check") {
        return run_headless_render_check();
    }

    // Omarchy / Waybar JSON status (`quel status --json`)
    if args.get(1).map(|s| s.as_str()) == Some("status") && args.iter().any(|a| a == "--json") {
        return print_omarchy_status_json();
    }

    // 1-Command Quel Box Oracle Free / VPS cloud-init generator (`quel box cloud-init`)
    if args.get(1).map(|s| s.as_str()) == Some("box")
        && args.get(2).map(|s| s.as_str()) == Some("cloud-init")
    {
        let spec = quel_core::QuelBoxSpec::default();
        println!("{}", quel_core::generate_oracle_cloud_init(&spec));
        return Ok(());
    }

    // Zero-RAM oneshot scheduled job runner (`quel --run-job <id>`)
    if let Some(pos) = args.iter().position(|a| a == "--run-job") {
        let job_id = args.get(pos + 1).map(|s| s.as_str()).unwrap_or("unknown");
        return run_scheduled_job_oneshot(job_id).await;
    }

    let demo_mode = args.iter().any(|a| a == "--demo");
    let allow_unsandboxed = args.iter().any(|a| a == "--allow-unsandboxed")
        || std::env::var("QUEL_ALLOW_UNSANDBOXED").is_ok_and(|v| v == "1");

    // Install panic hook so terminal raw mode / alt-screen / paste mode are always restored on panic
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = disable_raw_mode();
        let _ = execute!(
            io::stdout(),
            LeaveAlternateScreen,
            DisableMouseCapture,
            DisableBracketedPaste
        );
        prev_hook(info);
    }));

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(
        stdout,
        EnterAlternateScreen,
        EnableMouseCapture,
        EnableBracketedPaste
    )?;
    let _ = Osc7501State::Idle.emit(&mut stdout);

    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;
    terminal.clear()?;

    // Core orchestration channels
    let (core_tx, mut core_rx) = mpsc::unbounded_channel::<CoreEvent>();
    let (dispatch_tx, mut dispatch_rx) = mpsc::unbounded_channel::<BackendDispatch>();

    let mut app = if demo_mode {
        App::new_demo()
    } else {
        match QuelStore::open_default() {
            Ok(store) => App::new_live(store, dispatch_tx),
            Err(err) => {
                let mut fallback = App::new_demo();
                fallback.state.status_toast = Some(format!("SQLite fallback (demo): {err}"));
                fallback
            }
        }
    };

    app.allow_unsandboxed = allow_unsandboxed;
    if !demo_mode {
        // One-shot Warden probe so the top bar never claims a sandbox it does not have.
        let tx = core_tx.clone();
        tokio::spawn(async move {
            let ready = WardenRunner::default_runner().preflight().await.is_ok();
            let _ = tx.send(CoreEvent::SandboxStatus { ready });
        });
        app.reconcile_pool();
    }

    let (pty_tx, mut pty_rx) = mpsc::unbounded_channel::<String>();
    app.pty_manager.set_redraw_tx(pty_tx);

    // Kick off initial async live model sync + OS Keychain cloud key status probe!
    if !demo_mode {
        let (assets_tx, mut assets_rx) = mpsc::unbounded_channel();
        app.studio_assets_tx = Some(assets_tx);
        let assets_core_tx = core_tx.clone();
        tokio::spawn(async move {
            while let Some(assets) = assets_rx.recv().await {
                let _ = assets_core_tx.send(CoreEvent::StudioAssetsRefreshed(assets));
            }
        });
        app.sync_all_detected_providers();
        if let Some(tx) = &app.dispatch_tx {
            let _ = tx.send(BackendDispatch::ProbeCloudKeyStatuses);
        }
    }

    // Spawn async backend dispatcher for real CLI + Tier-1 Ollama turns & model syncing
    let worker_core_tx = core_tx.clone();
    tokio::spawn(async move {
        let ollama = Tier1OllamaClient::localhost();
        let secret_store = std::sync::Arc::new(quel_core::KeychainSecretStore::new());
        let mut active_jobs = ActiveJobs::default();
        let mut downloads_watch_cancel: Option<tokio_util::sync::CancellationToken> = None;
        while let Some(cmd) = dispatch_rx.recv().await {
            match cmd {
                BackendDispatch::CancelTurn { thread_id } => {
                    handle_cancel_turn(&mut active_jobs, thread_id, &worker_core_tx);
                }
                BackendDispatch::ReadClipboard {
                    attach_dir,
                    try_image,
                } => {
                    let tx_out = worker_core_tx.clone();
                    tokio::task::spawn_blocking(move || {
                        if try_image
                            && let Some(path) = clipboard::save_clipboard_image_to(&attach_dir)
                        {
                            let _ = tx_out.send(CoreEvent::ClipboardImage(path));
                            return;
                        }
                        if let Some(text) = clipboard::read_clipboard_text() {
                            let _ = tx_out.send(CoreEvent::ClipboardText(text));
                        }
                    });
                }
                BackendDispatch::SetWatchDownloads {
                    enabled,
                    dirs,
                    attach_dir,
                } => {
                    if let Some(prev) = downloads_watch_cancel.take() {
                        prev.cancel();
                    }
                    if enabled {
                        let cancel = tokio_util::sync::CancellationToken::new();
                        downloads_watch_cancel = Some(cancel.clone());
                        let tx_out = worker_core_tx.clone();
                        spawn_downloads_fs_watcher(dirs, attach_dir, cancel, tx_out);
                    }
                }
                BackendDispatch::SyncModels {
                    provider,
                    request_id,
                } => {
                    let ks = secret_store.clone();
                    let tx_out = worker_core_tx.clone();
                    tokio::spawn(async move {
                        let report = sync_models_for_provider_report_with_secrets(
                            &provider,
                            Some(ks.as_ref()),
                        )
                        .await;
                        send_models_report(&tx_out, provider, request_id, report);
                    });
                }
                BackendDispatch::SyncAllModels { requests } => {
                    let ks = secret_store.clone();
                    let tx_out = worker_core_tx.clone();
                    spawn_provider_syncs(&tx_out, &ks, requests);
                }
                BackendDispatch::ProbeColab => {
                    let tx_out = worker_core_tx.clone();
                    tokio::spawn(async move {
                        let status = probe_colab_status().await;
                        let _ = tx_out.send(CoreEvent::ColabProbed(status));
                    });
                }
                BackendDispatch::DiscoverTailscale => {
                    let tx_out = worker_core_tx.clone();
                    tokio::spawn(async move {
                        let peers = discover_tailscale_linux_peers().await;
                        let _ = tx_out.send(CoreEvent::TailscaleDiscovered(peers));
                    });
                }
                BackendDispatch::SaveSecret { alias, value } => {
                    let ks = secret_store.clone();
                    let tx_out = worker_core_tx.clone();
                    tokio::spawn(async move {
                        use quel_core::SecretStore;
                        match ks.set(&alias, value.into()).await {
                            Ok(()) => {
                                let _ = tx_out.send(CoreEvent::StatusToast(format!(
                                    "Saved secret `{alias}` ({:?})",
                                    ks.backend_kind()
                                )));
                                let native_keys = probe_native_keychain_keys(ks.as_ref()).await;
                                let _ = tx_out.send(CoreEvent::NativeKeysDetected(native_keys));
                                if let Some(sync_key) = provider_key_for_secret_alias(&alias) {
                                    // Immediately refresh ALL configured/installed providers in parallel.
                                    let requests = all_syncable_sync_requests(Some(&sync_key));
                                    spawn_provider_syncs(&tx_out, &ks, requests);
                                }
                            }
                            Err(e) => {
                                let _ = tx_out.send(CoreEvent::StatusToast(format!(
                                    "Failed saving secret `{alias}`: {e}"
                                )));
                            }
                        }
                    });
                }
                BackendDispatch::StartOpenRouterPkce { cancel } => {
                    let ks = secret_store.clone();
                    let tx_out = worker_core_tx.clone();
                    tokio::spawn(async move {
                        match quel_core::run_openrouter_pkce_flow(ks.as_ref(), cancel).await {
                            Ok(quel_core::OpenRouterAuthOutcome::Connected { key_prefix }) => {
                                let connected = probe_connected_cloud_providers(ks.as_ref()).await;
                                let _ = tx_out.send(CoreEvent::CloudKeyStatuses(connected));
                                let _ = tx_out.send(CoreEvent::StatusToast(format!(
                                    "✓ OpenRouter connected ({key_prefix}...) & saved to OS keychain"
                                )));
                                let requests = all_syncable_sync_requests(Some("openrouter"));
                                spawn_provider_syncs(&tx_out, &ks, requests);
                            }
                            Ok(quel_core::OpenRouterAuthOutcome::HeadlessFallback {
                                auth_url,
                                verifier,
                                ..
                            }) => {
                                let _ = tx_out.send(CoreEvent::OpenRouterHeadlessRequired {
                                    auth_url,
                                    verifier,
                                });
                            }
                            Ok(quel_core::OpenRouterAuthOutcome::Cancelled) => {
                                let _ = tx_out.send(CoreEvent::StatusToast(
                                    "OpenRouter OAuth cancelled".into(),
                                ));
                            }
                            Err(e) => {
                                let _ = tx_out.send(CoreEvent::StatusToast(format!(
                                    "OpenRouter OAuth error: {e}"
                                )));
                            }
                        }
                    });
                }
                BackendDispatch::CompleteHeadlessOpenRouter { code, verifier } => {
                    let ks = secret_store.clone();
                    let tx_out = worker_core_tx.clone();
                    tokio::spawn(async move {
                        match quel_core::complete_headless_openrouter_exchange(
                            &code,
                            &verifier,
                            ks.as_ref(),
                        )
                        .await
                        {
                            Ok(prefix) => {
                                let connected = probe_connected_cloud_providers(ks.as_ref()).await;
                                let _ = tx_out.send(CoreEvent::CloudKeyStatuses(connected));
                                let _ = tx_out.send(CoreEvent::StatusToast(format!(
                                    "✓ OpenRouter connected ({prefix}...) & saved to OS keychain"
                                )));
                                let requests = all_syncable_sync_requests(Some("openrouter"));
                                spawn_provider_syncs(&tx_out, &ks, requests);
                            }
                            Err(e) => {
                                let _ = tx_out.send(CoreEvent::StatusToast(format!(
                                    "OpenRouter code exchange failed: {e}"
                                )));
                            }
                        }
                    });
                }
                BackendDispatch::ValidateAndSaveProviderKey {
                    provider,
                    secret,
                    secondary,
                    cancel,
                } => {
                    let ks = secret_store.clone();
                    let tx_out = worker_core_tx.clone();
                    tokio::spawn(async move {
                        match quel_core::validate_and_save_provider_key(
                            provider,
                            secret.into(),
                            secondary,
                            ks.as_ref(),
                            cancel,
                        )
                        .await
                        {
                            Ok(msg) => {
                                let connected = probe_connected_cloud_providers(ks.as_ref()).await;
                                let _ = tx_out.send(CoreEvent::CloudKeyStatuses(connected));
                                let _ = tx_out.send(CoreEvent::StatusToast(format!("✓ {msg}")));
                                if let Some(sync_key) = provider_key_for_cloud_provider(provider) {
                                    let requests = all_syncable_sync_requests(Some(sync_key));
                                    spawn_provider_syncs(&tx_out, &ks, requests);
                                } else {
                                    let requests = all_syncable_sync_requests(None);
                                    spawn_provider_syncs(&tx_out, &ks, requests);
                                }
                            }
                            Err(e) => {
                                let _ = tx_out.send(CoreEvent::StatusToast(format!(
                                    "Provider validation failed: {e}"
                                )));
                            }
                        }
                    });
                }
                BackendDispatch::ProbeCloudKeyStatuses => {
                    let ks = secret_store.clone();
                    let tx_out = worker_core_tx.clone();
                    tokio::spawn(async move {
                        let connected = probe_connected_cloud_providers(ks.as_ref()).await;
                        let _ = tx_out.send(CoreEvent::CloudKeyStatuses(connected));
                        let native_keys = probe_native_keychain_keys(ks.as_ref()).await;
                        let _ = tx_out.send(CoreEvent::NativeKeysDetected(native_keys));
                    });
                }
                BackendDispatch::DeleteProviderKey { provider } => {
                    let ks = secret_store.clone();
                    let tx_out = worker_core_tx.clone();
                    tokio::spawn(async move {
                        use quel_core::SecretStore;
                        let spec = quel_core::provider_auth_spec(provider);
                        let _ = ks.delete(spec.keychain_alias).await;
                        if let Some(sec) = spec.secondary_alias {
                            let _ = ks.delete(sec).await;
                        }
                        let connected = probe_connected_cloud_providers(ks.as_ref()).await;
                        let _ = tx_out.send(CoreEvent::CloudKeyStatuses(connected));
                    });
                }
                BackendDispatch::DetectWranglerAccountId => {
                    let tx_out = worker_core_tx.clone();
                    tokio::spawn(async move {
                        if let Some(acct_id) =
                            quel_core::detect_cloudflare_account_id_via_wrangler().await
                        {
                            let _ = tx_out.send(CoreEvent::WranglerAccountDetected(acct_id));
                        }
                    });
                }
                BackendDispatch::BootstrapColabCli { cancel } => {
                    let tx_out = worker_core_tx.clone();
                    tokio::spawn(async move {
                        match quel_core::bootstrap_install_colab_cli(cancel).await {
                            Ok(msg) => {
                                let _ = tx_out.send(CoreEvent::StatusToast(format!(
                                    "✓ {msg} — press [7] again for `colab login`"
                                )));
                            }
                            Err(e) => {
                                let _ = tx_out.send(CoreEvent::StatusToast(format!(
                                    "Colab bootstrap failed: {e}"
                                )));
                            }
                        }
                    });
                }
                BackendDispatch::GenerateImage {
                    turn_id,
                    cancel,
                    thread_id,
                    prompt,
                    provider,
                    out_dir,
                    reference_images,
                    aspect_ratio,
                } => {
                    let tx_out = worker_core_tx.clone();
                    let ks = secret_store.clone();
                    let job_thread_id = thread_id.clone();
                    let job = tokio::spawn(async move {
                        use quel_core::SecretStore;
                        let mut provider = provider;
                        let mut auto_upgrade_note: Option<String> = None;
                        if !reference_images.is_empty() {
                            let selected_supports_refs = matches!(
                                provider,
                                quel_core::ImageGenProvider::NanoBananaFlash
                                    | quel_core::ImageGenProvider::NanoBananaLite
                                    | quel_core::ImageGenProvider::NanoBananaPro
                                    | quel_core::ImageGenProvider::CloudflareFluxFree
                            );
                            if !selected_supports_refs {
                                let gemini_key = ks
                                    .get("gemini_api_key")
                                    .await
                                    .ok()
                                    .flatten()
                                    .map(|s| s.to_string())
                                    .or_else(quel_core::resolve_gemini_api_key)
                                    .filter(|s| !s.trim().is_empty());
                                if gemini_key.is_some() {
                                    provider = quel_core::ImageGenProvider::NanoBananaFlash;
                                    auto_upgrade_note = Some(
                                        "Auto-upgraded to Gemini Nano Banana to preserve your reference image"
                                            .into(),
                                    );
                                } else {
                                    let cf_token = ks
                                        .get("cloudflare_api_token")
                                        .await
                                        .ok()
                                        .flatten()
                                        .map(|s| s.to_string())
                                        .or_else(|| std::env::var("CLOUDFLARE_API_TOKEN").ok())
                                        .or_else(|| std::env::var("CF_API_TOKEN").ok())
                                        .filter(|s| !s.trim().is_empty());
                                    let cf_account = ks
                                        .get("cloudflare_account_id")
                                        .await
                                        .ok()
                                        .flatten()
                                        .map(|s| s.to_string())
                                        .or_else(|| std::env::var("CLOUDFLARE_ACCOUNT_ID").ok())
                                        .or_else(|| std::env::var("CF_ACCOUNT_ID").ok())
                                        .filter(|s| !s.trim().is_empty());
                                    if cf_token.is_some() && cf_account.is_some() {
                                        provider = quel_core::ImageGenProvider::CloudflareFluxFree;
                                        auto_upgrade_note = Some(
                                            "Auto-upgraded to Cloudflare FLUX.2 to preserve your reference image"
                                                .into(),
                                        );
                                    } else {
                                        let msg = "Reference image compositing needs a multimodal image provider. Set GEMINI_API_KEY for Gemini Nano Banana, or configure Cloudflare credentials for FLUX.2-dev (Workers AI FLUX.2-klein-4B). Refusing to generate a generic image without your attached photo."
                                            .to_string();
                                        let _ = tx_out.send(CoreEvent::ImageError {
                                            turn_id,
                                            thread_id,
                                            message: msg,
                                        });
                                        return;
                                    }
                                }
                            }
                        }
                        let gen_fut = async {
                            match provider {
                                quel_core::ImageGenProvider::PollinationsFluxFree => {
                                    quel_core::generate_pollinations_flux_image(
                                        &prompt, 1280, 720, &out_dir,
                                    )
                                    .await
                                }
                                quel_core::ImageGenProvider::HuggingFaceFluxFree => {
                                    let token = ks
                                        .get("hf_token")
                                        .await
                                        .ok()
                                        .flatten()
                                        .map(|s| s.to_string())
                                        .or_else(|| std::env::var("HF_TOKEN").ok())
                                        .or_else(|| std::env::var("HUGGINGFACE_TOKEN").ok())
                                        .filter(|s| !s.trim().is_empty());
                                    if let Some(tok) = token {
                                        quel_core::generate_huggingface_flux_image_with_token(
                                            &prompt, &tok, &out_dir,
                                        )
                                        .await
                                    } else {
                                        let _ = tx_out.send(CoreEvent::ProviderKeyRequired {
                                            provider: quel_core::CloudProviderId::HuggingFace,
                                        });
                                        Err(anyhow::anyhow!(
                                            "Hugging Face token needed — opened masked prompt bar (https://huggingface.co/settings/tokens/new?preset=inference&displayName=quel-dev-studio)"
                                        ))
                                    }
                                }
                                quel_core::ImageGenProvider::CloudflareFluxFree => {
                                    if !reference_images.is_empty() {
                                        generate_cloudflare_flux2_with_refs(
                                            ks.as_ref(),
                                            &prompt,
                                            &reference_images,
                                            &out_dir,
                                            aspect_ratio.as_deref(),
                                            &cancel,
                                        )
                                        .await
                                    } else {
                                        let token = ks
                                            .get("cloudflare_api_token")
                                            .await
                                            .ok()
                                            .flatten()
                                            .map(|s| s.to_string())
                                            .or_else(|| std::env::var("CF_API_TOKEN").ok())
                                            .filter(|s| !s.trim().is_empty());
                                        let account = ks
                                            .get("cloudflare_account_id")
                                            .await
                                            .ok()
                                            .flatten()
                                            .map(|s| s.to_string())
                                            .or_else(|| std::env::var("CF_ACCOUNT_ID").ok())
                                            .filter(|s| !s.trim().is_empty());
                                        if let (Some(acct), Some(tok)) = (account, token) {
                                            quel_core::generate_cloudflare_flux_image_with_creds(
                                                &prompt, &acct, &tok, &out_dir,
                                            )
                                            .await
                                        } else {
                                            let _ = tx_out.send(CoreEvent::ProviderKeyRequired {
                                                provider:
                                                    quel_core::CloudProviderId::CloudflareWorkersAi,
                                            });
                                            Err(anyhow::anyhow!(
                                                "Cloudflare API Token + Account ID needed — opened masked prompt bar (https://dash.cloudflare.com/profile/api-tokens)"
                                            ))
                                        }
                                    }
                                }
                                quel_core::ImageGenProvider::NanoBananaFlash
                                | quel_core::ImageGenProvider::NanoBananaLite
                                | quel_core::ImageGenProvider::NanoBananaPro => {
                                    let api_key = ks
                                        .get("gemini_api_key")
                                        .await
                                        .ok()
                                        .flatten()
                                        .map(|s| s.to_string())
                                        .or_else(quel_core::resolve_gemini_api_key)
                                        .filter(|s| !s.trim().is_empty());
                                    if let Some(key) = api_key {
                                        let model = match provider {
                                            quel_core::ImageGenProvider::NanoBananaLite => {
                                                quel_core::NanoBananaModel::FlashLiteImage
                                            }
                                            quel_core::ImageGenProvider::NanoBananaPro => {
                                                quel_core::NanoBananaModel::ProImage
                                            }
                                            _ => quel_core::NanoBananaModel::FlashImage,
                                        };
                                        quel_core::generate_nano_banana_image(
                                            &prompt,
                                            model,
                                            &key,
                                            &out_dir,
                                            &reference_images,
                                            aspect_ratio.as_deref(),
                                        )
                                        .await
                                    } else {
                                        let _ = tx_out.send(CoreEvent::ProviderKeyRequired {
                                            provider: quel_core::CloudProviderId::GoogleAiStudio,
                                        });
                                        Err(anyhow::anyhow!(
                                            "Google AI Studio / Nano Banana API key needed — opened masked prompt bar (https://aistudio.google.com/api-keys)"
                                        ))
                                    }
                                }
                                quel_core::ImageGenProvider::AgnesImage21Flash
                                | quel_core::ImageGenProvider::AgnesImage20Flash => {
                                    let api_key = ks
                                        .get("agnes_api_key")
                                        .await
                                        .ok()
                                        .flatten()
                                        .map(|s| s.to_string())
                                        .or_else(|| std::env::var("AGNES_API_KEY").ok())
                                        .filter(|s| !s.trim().is_empty());
                                    if let Some(key) = api_key {
                                        let model_id = match provider {
                                            quel_core::ImageGenProvider::AgnesImage20Flash => {
                                                "agnes-image-2.0-flash"
                                            }
                                            _ => "agnes-image-2.1-flash",
                                        };
                                        quel_core::generate_agnes_image_with_key(
                                            &prompt, model_id, &key, &out_dir,
                                        )
                                        .await
                                    } else {
                                        let _ = tx_out.send(CoreEvent::ProviderKeyRequired {
                                            provider: quel_core::CloudProviderId::AgnesAi,
                                        });
                                        Err(anyhow::anyhow!(
                                            "Agnes AI API key needed — opened masked prompt bar (https://platform.agnes-ai.com/)"
                                        ))
                                    }
                                }
                                quel_core::ImageGenProvider::LocalBrandSvg => {
                                    quel_core::generate_local_brand_svg_image(&prompt, &out_dir)
                                }
                                other => Err(anyhow::anyhow!(
                                    "{} runs via chat bot / MCP rather than direct Rust API",
                                    other.label()
                                )),
                            }
                        };

                        let result = tokio::select! {
                            biased;
                            _ = cancel.cancelled() => {
                                let _ = tx_out.send(CoreEvent::TurnCancelled { thread_id });
                                return;
                            }
                            res = gen_fut => res,
                        };

                        match result {
                            Ok(mut res) => {
                                if let Some(note) = auto_upgrade_note {
                                    let base = res.caption.take().unwrap_or_default();
                                    res.caption = Some(if base.trim().is_empty() {
                                        note
                                    } else {
                                        format!("{base}\n{note}")
                                    });
                                }
                                let _ = tx_out.send(CoreEvent::ImageGenerated {
                                    turn_id,
                                    thread_id,
                                    path: res.path.to_string_lossy().to_string(),
                                    model: res.model,
                                    bytes: res.bytes_written,
                                    caption: res.caption,
                                });
                            }
                            Err(err) => {
                                let _ = tx_out.send(CoreEvent::ImageError {
                                    turn_id,
                                    thread_id,
                                    message: format!("{} error: {err}", provider.label()),
                                });
                            }
                        }
                    });
                    active_jobs.track(turn_id, job_thread_id, job.abort_handle());
                }
                BackendDispatch::ChatTurn {
                    turn_id,
                    cancel,
                    thread_id,
                    bot_handle,
                    runtime,
                    model,
                    effort,
                    worktree,
                    warden_policy,
                    allow_unsandboxed,
                    sandbox_network_mode,
                    permission_mode,
                    system_prompt,
                    user_prompt,
                    resume_session,
                } => {
                    let tx_out = worker_core_tx.clone();
                    let client = ollama.clone();
                    let ks = secret_store.clone();
                    let job_thread_id = thread_id.clone();
                    let job = tokio::spawn(async move {
                        let (turn_tx, mut turn_rx) = mpsc::channel::<TurnEvent>(64);
                        let tid_stream = thread_id.clone();
                        let tx_stream = tx_out.clone();
                        let forwarder = tokio::spawn(async move {
                            while let Some(ev) = turn_rx.recv().await {
                                match ev {
                                    TurnEvent::Delta(d) => {
                                        let _ = tx_stream.send(CoreEvent::TurnDelta {
                                            turn_id,
                                            thread_id: tid_stream.clone(),
                                            delta: d,
                                        });
                                    }
                                    TurnEvent::Finished { full_text, model } => {
                                        let _ = tx_stream.send(CoreEvent::TurnFinished {
                                            turn_id,
                                            thread_id: tid_stream.clone(),
                                            full_text,
                                            model,
                                        });
                                    }
                                    TurnEvent::Cancelled { .. } => {
                                        let _ = tx_stream.send(CoreEvent::TurnCancelled {
                                            thread_id: tid_stream.clone(),
                                        });
                                    }
                                    TurnEvent::Error(e) => {
                                        let _ = tx_stream.send(CoreEvent::TurnFailed {
                                            turn_id,
                                            thread_id: tid_stream.clone(),
                                            error: e,
                                        });
                                    }
                                    TurnEvent::Spawned { pid } => {
                                        let _ = tx_stream.send(CoreEvent::TurnSpawned {
                                            turn_id,
                                            thread_id: tid_stream.clone(),
                                            pid,
                                        });
                                    }
                                    TurnEvent::Thinking(t) => {
                                        let _ = tx_stream.send(CoreEvent::ThinkingDelta {
                                            turn_id,
                                            thread_id: tid_stream.clone(),
                                            text: t,
                                        });
                                    }
                                    TurnEvent::ToolStarted { name, summary } => {
                                        let _ = tx_stream.send(CoreEvent::ToolStarted {
                                            turn_id,
                                            thread_id: tid_stream.clone(),
                                            name,
                                            summary,
                                        });
                                    }
                                    TurnEvent::ToolFinished { name, ok, summary } => {
                                        let _ = tx_stream.send(CoreEvent::ToolFinished {
                                            turn_id,
                                            thread_id: tid_stream.clone(),
                                            name,
                                            ok,
                                            summary,
                                        });
                                    }
                                    TurnEvent::WardenEgressBlocked { host } => {
                                        let _ = tx_stream.send(CoreEvent::WardenEgressBlocked {
                                            turn_id,
                                            thread_id: tid_stream.clone(),
                                            host,
                                        });
                                    }
                                    TurnEvent::AskQuestion(card) => {
                                        let _ = tx_stream.send(CoreEvent::AskQuestion {
                                            turn_id,
                                            thread_id: tid_stream.clone(),
                                            card,
                                        });
                                    }
                                    TurnEvent::SessionId(session_id) => {
                                        let _ = tx_stream.send(CoreEvent::SessionId {
                                            turn_id,
                                            thread_id: tid_stream.clone(),
                                            session_id,
                                        });
                                    }
                                }
                            }
                        });

                        let native_provider = native_http_provider_from_runtime(&runtime);
                        let failure: Option<String> = if let Some(provider) = native_provider {
                            let chosen = if model.trim().is_empty()
                                || model.eq_ignore_ascii_case("default")
                            {
                                if provider == NativeHttpProvider::Ollama {
                                    "qwen2.5-coder".to_string()
                                } else {
                                    model.clone()
                                }
                            } else {
                                model.clone()
                            };
                            let key_alias: Option<String> = match &provider {
                                NativeHttpProvider::OpenAi => Some("openai_api_key".into()),
                                NativeHttpProvider::Anthropic => Some("anthropic_api_key".into()),
                                NativeHttpProvider::Gemini => Some("gemini_api_key".into()),
                                NativeHttpProvider::OpenRouter => Some("openrouter_api_key".into()),
                                NativeHttpProvider::Ollama => None,
                                NativeHttpProvider::Custom(id) => {
                                    Some(format!("custom_provider:{id}"))
                                }
                            };
                            let key_override = match key_alias {
                                Some(alias) => ks
                                    .get(&alias)
                                    .await
                                    .ok()
                                    .flatten()
                                    .map(|s| s.trim().to_string())
                                    .filter(|s| !s.is_empty()),
                                None => None,
                            };
                            match stream_native_http_cancellable_with_key(
                                provider.clone(),
                                &chosen,
                                &system_prompt,
                                &user_prompt,
                                key_override.as_deref(),
                                turn_tx.clone(),
                                cancel.clone(),
                            )
                            .await
                            {
                                Ok(_) => None,
                                Err(err)
                                    if provider == NativeHttpProvider::Ollama
                                        && err.to_string().contains("404") =>
                                {
                                    // Fall back to the first installed local model on HTTP 404.
                                    match client.list_models().await {
                                        Ok(models) if !models.is_empty() => {
                                            let fallback_model = models[0].clone();
                                            match client
                                                .stream_chat_cancellable(
                                                    &fallback_model,
                                                    &system_prompt,
                                                    &user_prompt,
                                                    turn_tx,
                                                    cancel.clone(),
                                                )
                                                .await
                                            {
                                                Ok(_) => None,
                                                Err(retry_err) => {
                                                    Some(format!("Ollama error: {retry_err}"))
                                                }
                                            }
                                        }
                                        _ => {
                                            drop(turn_tx);
                                            Some(format!(
                                                "[{bot_handle}] Ollama model `{chosen}` not found at 127.0.0.1:11434. Type @provider to switch to claude/gemini/codex/kiro/opencode."
                                            ))
                                        }
                                    }
                                }
                                Err(err) => {
                                    drop(turn_tx);
                                    Some(format!(
                                        "[{bot_handle}] {} error ({chosen}): {err}",
                                        provider.label()
                                    ))
                                }
                            }
                        } else {
                            let sandbox = CliSandbox::new(worktree, warden_policy)
                                .allow_unsandboxed(allow_unsandboxed)
                                .with_network_mode(sandbox_network_mode);
                            match dispatch_cli_turn_with_mode_and_session(
                                &runtime,
                                &model,
                                &effort,
                                &system_prompt,
                                &user_prompt,
                                &sandbox,
                                permission_mode,
                                resume_session.as_deref(),
                                turn_tx,
                                cancel.clone(),
                            )
                            .await
                            {
                                Ok(_) => None,
                                Err(err) => {
                                    Some(format!("[{bot_handle}] `{runtime}` failed: {err}"))
                                }
                            }
                        };

                        // Always drain forwarder BEFORE reporting a failure
                        let _ = forwarder.await;
                        if !cancel.is_cancelled()
                            && let Some(error) = failure
                        {
                            let _ = tx_out.send(CoreEvent::TurnFailed {
                                turn_id,
                                thread_id,
                                error,
                            });
                        }
                    });
                    active_jobs.track(turn_id, job_thread_id, job.abort_handle());
                }
            }
        }
    });

    // Dedicated OS-blocking crossterm reader thread -> zero idle CPU (no 60 FPS spin loop)
    let (term_tx, mut term_rx) = mpsc::unbounded_channel::<Event>();
    std::thread::spawn(move || {
        while let Ok(ev) = event::read() {
            if term_tx.send(ev).is_err() {
                break;
            }
        }
    });

    // Initial render
    terminal.draw(|f| ui::render(f, &app))?;

    // 30 FPS streaming redraw throttle state (key/mouse/tool/finish events still redraw immediately)
    let mut stream_dirty = false;
    let mut next_stream_draw: Option<tokio::time::Instant> = None;

    // Strictly event-driven tokio::select! loop:
    // Sleeps at 0.0% CPU when idle; arms a 120ms spinner tick ONLY while a bot turn is actively running,
    // or a one-shot timer when a timed status toast (e.g. 2s "Copied to clipboard") is active.
    loop {
        let busy = app.is_busy();
        let toast_wait = app
            .toast_expires_at
            .map(|dl| dl.saturating_duration_since(std::time::Instant::now()));
        let pool_wait = app
            .pool_next_deadline()
            .map(|dl| dl.saturating_duration_since(std::time::Instant::now()));
        tokio::select! {
            Some(ev) = term_rx.recv() => {
                match ev {
                    Event::Key(key) => {
                        app.handle_key(key);
                        // Apply native text-select mouse capture toggle (Alt+M / F2)
                        if let Some(enable_mouse) = app.pending_mouse_capture_toggle.take() {
                            if enable_mouse {
                                let _ = execute!(terminal.backend_mut(), EnableMouseCapture);
                            } else {
                                let _ = execute!(terminal.backend_mut(), DisableMouseCapture);
                            }
                        }
                        // Emit OSC 52 + arboard + wl-copy/xclip for instant copy
                        if let Some(clip) = app.pending_clipboard_copy.take() {
                            clipboard::copy_to_clipboard(&clip);
                        }
                        // Emit OSC 7501 status updates (e.g. Idle on Esc cancel)
                        if let Some(osc) = app.pending_osc_7501.take() {
                            let _ = osc.emit(&mut io::stdout());
                        }
                        if app.should_quit {
                            break;
                        }
                        if app.reconcile_pool() {
                            run_pool_sweep(&mut app, &core_tx);
                        }
                        app.sync_pty_focus();
                        app.evict_studio_preview_if_needed();
                        terminal.draw(|f| ui::render(f, &app))?;
                    }
                    Event::Paste(text) => {
                        app.handle_paste(&text);
                        terminal.draw(|f| ui::render(f, &app))?;
                    }
                    Event::Mouse(mouse) => match mouse.kind {
                        MouseEventKind::Down(MouseButton::Left) => {
                            if app.handle_mouse_click(mouse.column, mouse.row) {
                                terminal.draw(|f| ui::render(f, &app))?;
                            }
                        }
                        MouseEventKind::Drag(MouseButton::Left) => {
                            if app.handle_mouse_drag(mouse.column, mouse.row) {
                                terminal.draw(|f| ui::render(f, &app))?;
                            }
                        }
                        MouseEventKind::Up(MouseButton::Left) => {
                            if app.handle_mouse_up(mouse.column, mouse.row) {
                                if let Some(clip) = app.pending_clipboard_copy.take() {
                                    clipboard::copy_to_clipboard(&clip);
                                }
                                terminal.draw(|f| ui::render(f, &app))?;
                            }
                        }
                        MouseEventKind::ScrollUp => {
                            app.scroll_chat_up(3);
                            terminal.draw(|f| ui::render(f, &app))?;
                        }
                        MouseEventKind::ScrollDown => {
                            app.scroll_chat_down(3);
                            terminal.draw(|f| ui::render(f, &app))?;
                        }
                        _ => {}
                    },
                    Event::Resize(_, _) => {
                        terminal.draw(|f| ui::render(f, &app))?;
                        if let Some(r) = app.main_rect.get() {
                            let rows = r.height.saturating_sub(2).max(8);
                            let cols = r.width.saturating_sub(2).max(40);
                            app.pty_manager.resize_all(rows, cols);
                        }
                    }
                    _ => {}
                }
            }
            Some(_pty_id) = pty_rx.recv() => {
                // Drain burst PTY redraw pings before a single frame draw
                while pty_rx.try_recv().is_ok() {}
                terminal.draw(|f| ui::render(f, &app))?;
            }
            Some(first_ev) = core_rx.recv() => {
                // Coalesce burst streaming deltas before a single terminal.draw()
                let mut batch = vec![first_ev];
                while batch.len() < 64 {
                    match core_rx.try_recv() {
                        Ok(ev) => batch.push(ev),
                        Err(_) => break,
                    }
                }
                let only_stream_deltas = batch.iter().all(|ev| {
                    matches!(
                        ev,
                        CoreEvent::TurnDelta { .. } | CoreEvent::ThinkingDelta { .. }
                    )
                });
                for core_ev in batch {
                    match core_ev {
                        CoreEvent::TurnDelta { turn_id, thread_id, delta } => {
                            if app.is_turn_active(turn_id) {
                                app.append_stream_delta_for_turn(turn_id, &thread_id, &delta);
                            }
                        }
                        CoreEvent::ThinkingDelta { turn_id, thread_id, text } => {
                            if app.is_turn_active(turn_id) {
                                app.append_thinking_delta_for_turn(turn_id, &thread_id, &text);
                            }
                        }
                        CoreEvent::ToolStarted { turn_id, thread_id, name, summary } => {
                            if app.is_turn_active(turn_id) {
                                app.record_tool_started_for_turn(turn_id, &thread_id, name, summary);
                            }
                        }
                        CoreEvent::ToolFinished { turn_id, thread_id, name, ok, summary } => {
                            if app.is_turn_active(turn_id) {
                                app.record_tool_finished_for_turn(turn_id, &thread_id, name, ok, summary);
                            }
                        }
                        CoreEvent::ImageGenerated { turn_id, thread_id, path, model, bytes, caption } => {
                            if !app.is_turn_active(turn_id) {
                                continue;
                            }
                            app.complete_turn_id(turn_id);
                            let kb = (bytes as f64) / 1024.0;
                            let cap = caption.map(|c| format!("\n\n{c}")).unwrap_or_default();
                            let elapsed = app
                                .thread_runs
                                .get(&turn_id)
                                .map(|r| r.started_at.elapsed().as_millis() as u64);
                            let msg = quel_core::ChatMessage {
                                sender: "Image Studio".into(),
                                handle: "@studio".into(),
                                timestamp: "just now".into(),
                                body: format!(
                                    "Generated real raster image via **`{model}`** ({kb:.1} KiB):\n- Saved to `{path}`\n- Open `/dev-studio` and press **`o`** to view it!{cap}"
                                ),
                                thinking: None,
                                thinking_expanded: false,
                                tool_calls: vec![quel_core::ToolCallRecord {
                                    name: "imagegen".into(),
                                    summary: path.clone(),
                                    ok: Some(true),
                                    duration_ms: elapsed,
                                }],
                                duration_ms: elapsed,
                                ask_card: None,
                                is_user: false,
                            };
                            // Only the focused thread's visible list is touched; always persisted per thread.
                            app.complete_image_turn_for_turn(turn_id, &thread_id, msg);
                            app.record_generated_thread_artifact(&thread_id, &path, &model);
                            app.register_generated_studio_asset(&path, &model, bytes);
                            app.state.status_toast = Some(format!("✓ {model} saved {path} — open /dev-studio & press [o]"));
                        }
                        CoreEvent::ImageError { turn_id, thread_id, message } => {
                            if !app.is_turn_active(turn_id) {
                                continue;
                            }
                            app.complete_turn_id(turn_id);
                            let elapsed = app
                                .thread_runs
                                .get(&turn_id)
                                .map(|r| r.started_at.elapsed().as_millis() as u64);
                            let msg = quel_core::ChatMessage {
                                sender: "Image Studio".into(),
                                handle: "@studio".into(),
                                timestamp: "just now".into(),
                                body: format!(
                                    "Image generation failed:\n- `{message}`\n- Tip: Open `/dev-studio` and press **`i`** to switch image models (or wait a few seconds if Pollinations rate-limited you)."
                                ),
                                thinking: None,
                                thinking_expanded: false,
                                tool_calls: vec![quel_core::ToolCallRecord {
                                    name: "imagegen".into(),
                                    summary: message.clone(),
                                    ok: Some(false),
                                    duration_ms: elapsed,
                                }],
                                duration_ms: elapsed,
                                ask_card: None,
                                is_user: false,
                            };
                            app.complete_image_turn_for_turn(turn_id, &thread_id, msg);
                            app.state.status_toast = Some(message);
                        }
                        CoreEvent::TurnFinished { turn_id, thread_id, full_text, model } => {
                            if !app.is_turn_active(turn_id) {
                                continue;
                            }
                            app.complete_turn_id(turn_id);
                            app.finish_stream_turn_for_turn(turn_id, &thread_id, full_text, &model);
                        }
                        CoreEvent::TurnCancelled { thread_id } => {
                            app.handle_turn_cancelled(&thread_id);
                        }
                        CoreEvent::TurnFailed { turn_id, thread_id, error } => {
                            if app.is_turn_active(turn_id) {
                                app.complete_turn_id(turn_id);
                                app.fail_thread_turn_for_turn(turn_id, &thread_id, &error);
                            }
                        }
                        CoreEvent::TurnSpawned { turn_id, thread_id, pid } => {
                            if app.is_turn_active(turn_id) {
                                app.record_turn_pid(&thread_id, pid);
                            }
                        }
                        CoreEvent::SessionId {
                            turn_id,
                            thread_id,
                            session_id,
                        } => {
                            app.record_cli_session_id_for_turn(turn_id, &thread_id, session_id);
                        }
                        CoreEvent::SandboxStatus { ready } => {
                            app.warden_ready = Some(ready);
                        }
                        CoreEvent::ModelsSynced {
                            provider,
                            request_id,
                            models,
                            warning,
                            source_summary,
                        } => {
                            app.apply_synced_models_report(
                                provider,
                                request_id,
                                models,
                                warning,
                                source_summary,
                            );
                        }
                        CoreEvent::ColabProbed(status) => {
                            app.connect.colab_status = status;
                        }
                        CoreEvent::TailscaleDiscovered(peers) => {
                            let n = peers.len();
                            app.connect.tailscale_peers = peers;
                            if n > 0 {
                                app.state.status_toast = Some(format!("Discovered {n} Tailscale Linux peer(s)"));
                            }
                        }
                        CoreEvent::OpenRouterHeadlessRequired { auth_url, verifier } => {
                            app.provider_auth_prompt = Some(app::ProviderAuthPrompt {
                                provider: quel_core::CloudProviderId::OpenRouter,
                                masked_input: String::new(),
                                secondary_input: String::new(),
                                editing_secondary: false,
                                headless_pkce_verifier: Some(verifier),
                                status_line: format!(
                                    "SSH detected — open {auth_url} locally & paste returned `code` below:"
                                ),
                            });
                        }
                        CoreEvent::WranglerAccountDetected(acct_id) => {
                            if let Some(prompt) = &mut app.provider_auth_prompt
                                && prompt.provider == quel_core::CloudProviderId::CloudflareWorkersAi
                                && prompt.secondary_input.is_empty()
                            {
                                prompt.secondary_input = acct_id;
                                prompt.status_line =
                                    "Auto-detected Cloudflare Account ID via `wrangler whoami`!".into();
                            }
                        }
                        CoreEvent::ProviderKeyRequired { provider } => {
                            app.start_cloud_provider_auth(provider);
                        }
                        CoreEvent::CloudKeyStatuses(connected) => {
                            let newly_connected: Vec<quel_core::CloudProviderId> = connected
                                .iter()
                                .copied()
                                .filter(|id| !app.connected_cloud_providers.contains(id))
                                .collect();
                            app.connected_cloud_providers = connected.into_iter().collect();
                            for id in newly_connected {
                                if let Some(sync_key) = provider_key_for_cloud_provider(id) {
                                    app.request_model_sync(sync_key);
                                }
                            }
                        }
                        CoreEvent::NativeKeysDetected(keys) => {
                            app.native_keychain_providers = keys.into_iter().collect();
                        }
                        CoreEvent::ClipboardImage(path) => {
                            let label = app.attach_composer_image(path);
                            app.state.status_toast = Some(format!("Attached image {label}"));
                        }
                        CoreEvent::ClipboardText(text) => {
                            app.handle_paste(&text);
                        }
                        CoreEvent::StudioAssetsRefreshed(assets) => {
                            app.apply_studio_assets(assets);
                        }
                        CoreEvent::PoolRssSampled(samples) => {
                            app.apply_pool_rss_samples(&samples);
                        }
                        CoreEvent::WatchedDownloadImage(path) => {
                            app.notify_watched_download_image(path);
                        }
                        CoreEvent::StatusToast(msg) => {
                            app.state.status_toast = Some(msg);
                        }
                        CoreEvent::WardenEgressBlocked {
                            turn_id,
                            thread_id,
                            host,
                        } => {
                            app.record_warden_egress_blocked(turn_id, &thread_id, host);
                        }
                        CoreEvent::AskQuestion {
                            turn_id,
                            thread_id,
                            card,
                        } => {
                            app.record_turn_ask_card(turn_id, &thread_id, card);
                        }
                    }
                }
                if app.reconcile_pool() {
                    run_pool_sweep(&mut app, &core_tx);
                }
                if let Some(osc) = app.pending_osc_7501.take() {
                    let _ = osc.emit(&mut io::stdout());
                }
                if only_stream_deltas {
                    stream_dirty = true;
                    if next_stream_draw.is_none() {
                        next_stream_draw = Some(
                            tokio::time::Instant::now() + std::time::Duration::from_millis(33),
                        );
                    }
                } else {
                    stream_dirty = false;
                    next_stream_draw = None;
                    terminal.draw(|f| ui::render(f, &app))?;
                }
            }
            _ = tokio::time::sleep_until(
                next_stream_draw.unwrap_or_else(tokio::time::Instant::now),
            ), if stream_dirty && next_stream_draw.is_some() => {
                stream_dirty = false;
                next_stream_draw = None;
                terminal.draw(|f| ui::render(f, &app))?;
            }
            _ = tokio::time::sleep(std::time::Duration::from_millis(120)), if busy => {
                app.advance_spinner();
                // ~1 Hz off-thread `/proc` RSS/PSS sampling, ONLY while a turn is running (no idle cost)
                if app.spinner_tick % 8 == 0 {
                    let pids = app.in_flight_pool_pids();
                    if !pids.is_empty() {
                        let tx_rss = core_tx.clone();
                        tokio::task::spawn_blocking(move || {
                            let samples: Vec<(String, f32)> = pids
                                .into_iter()
                                .filter_map(|(h, pid)| {
                                    quel_mux::process_tree_mem_mib(pid).map(|mib| (h, mib))
                                })
                                .collect();
                            if !samples.is_empty() {
                                let _ = tx_rss.send(CoreEvent::PoolRssSampled(samples));
                            }
                        });
                    }
                }
                app.expire_toast_if_needed();
                stream_dirty = false;
                next_stream_draw = None;
                terminal.draw(|f| ui::render(f, &app))?;
            }
            _ = tokio::time::sleep(pool_wait.unwrap_or_default()), if pool_wait.is_some() => {
                // One-shot: next Warm -> Cold deadline (no polling; no timer at all when nothing is warm)
                run_pool_sweep(&mut app, &core_tx);
                terminal.draw(|f| ui::render(f, &app))?;
            }
            _ = tokio::time::sleep(toast_wait.unwrap_or_default()), if toast_wait.is_some() && !busy => {
                if app.expire_toast_if_needed() {
                    terminal.draw(|f| ui::render(f, &app))?;
                }
            }
            else => break,
        }
    }

    // Cancel all active turns and reap child process groups before leaving the alternate screen.
    app.cancel_active_turns();
    // Shut down any shared `opencode serve` daemons so zero orphan processes remain on exit.
    quel_core::global_workspace_pool().shutdown_all().await;

    disable_raw_mode()?;
    execute!(
        terminal.backend_mut(),
        LeaveAlternateScreen,
        DisableMouseCapture,
        DisableBracketedPaste
    )?;
    terminal.show_cursor()?;
    Ok(())
}

async fn generate_cloudflare_flux2_with_refs(
    ks: &dyn quel_core::SecretStore,
    prompt: &str,
    reference_images: &[std::path::PathBuf],
    out_dir: &std::path::Path,
    aspect_ratio: Option<&str>,
    cancel: &tokio_util::sync::CancellationToken,
) -> Result<quel_core::NanoBananaResult> {
    use quel_core::MediaBackend;

    let token = ks
        .get("cloudflare_api_token")
        .await
        .ok()
        .flatten()
        .map(|s| s.to_string())
        .or_else(|| std::env::var("CLOUDFLARE_API_TOKEN").ok())
        .or_else(|| std::env::var("CF_API_TOKEN").ok())
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            anyhow::anyhow!(
                "Cloudflare API token not configured for FLUX.2 reference-image generation"
            )
        })?;
    let account = ks
        .get("cloudflare_account_id")
        .await
        .ok()
        .flatten()
        .map(|s| s.to_string())
        .or_else(|| std::env::var("CLOUDFLARE_ACCOUNT_ID").ok())
        .or_else(|| std::env::var("CF_ACCOUNT_ID").ok())
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            anyhow::anyhow!(
                "Cloudflare Account ID not configured for FLUX.2 reference-image generation"
            )
        })?;

    let out_dir_owned = out_dir.to_path_buf();
    tokio::task::spawn_blocking(move || std::fs::create_dir_all(&out_dir_owned))
        .await
        .map_err(|e| anyhow::anyhow!("create output directory task failed: {e}"))??;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let output_path = out_dir.join(format!("cf-flux2-{stamp}.jpg"));
    let mut req = quel_core::MediaRequest::image(prompt.to_string(), output_path);
    req.kind = quel_core::MediaKind::CharacterConsistentImage;
    req.model = Some("@cf/black-forest-labs/flux-2-klein-4b".into());
    req.reference_images = reference_images.to_vec();
    let (width, height) = quel_core::dimensions_for_aspect_ratio(aspect_ratio);
    req.width = width;
    req.height = height;

    let backend = quel_core::CloudflareStudioBackend {
        account_id: Some(account),
        api_token: Some(token),
    };
    let out = tokio::select! {
        biased;
        _ = cancel.cancelled() => anyhow::bail!("Cloudflare reference-image generation cancelled"),
        res = backend.generate(&req) => res.map_err(|e| anyhow::anyhow!(e.to_string()))?,
    };
    let metadata_path = out.path.clone();
    let bytes_written = tokio::task::spawn_blocking(move || {
        std::fs::metadata(&metadata_path)
            .map(|m| m.len() as usize)
            .unwrap_or(0)
    })
    .await
    .unwrap_or(0);
    Ok(quel_core::NanoBananaResult {
        path: out.path,
        model: "@cf/black-forest-labs/flux-2-klein-4b".into(),
        caption: Some(
            "Generated via Cloudflare FLUX.2 (FLUX.2-klein-4B) using reference image(s)".into(),
        ),
        bytes_written,
    })
}

async fn probe_native_keychain_keys(ks: &dyn quel_core::SecretStore) -> Vec<String> {
    let mut keys = Vec::new();
    for (provider, alias) in [
        ("openai", "openai_api_key"),
        ("anthropic", "anthropic_api_key"),
    ] {
        let has_key = ks
            .get(alias)
            .await
            .ok()
            .flatten()
            .is_some_and(|s| !s.trim().is_empty());
        if has_key {
            keys.push(provider.to_string());
        }
    }
    keys
}

async fn probe_connected_cloud_providers(
    ks: &dyn quel_core::SecretStore,
) -> Vec<quel_core::CloudProviderId> {
    let mut connected = Vec::new();
    for spec in quel_core::CLOUD_PROVIDER_SPECS {
        if spec.id == quel_core::CloudProviderId::GoogleColabGpu {
            if quel_core::ColabBootstrapPlan::detect().has_colab {
                connected.push(spec.id);
            }
            continue;
        }
        let has_key = ks
            .get(spec.keychain_alias)
            .await
            .ok()
            .flatten()
            .is_some_and(|s| !s.trim().is_empty());
        if has_key {
            connected.push(spec.id);
        }
    }
    connected
}

fn print_omarchy_status_json() -> Result<()> {
    let caps = CgroupCaps::detect();
    let pressure = MemoryPressure::read_host();
    let pool = WorkerPool::new(&caps);
    let snap = pool.snapshot(0, 4, &pressure);
    let status = OmarchyStatus::from_pool(&snap, 0);
    println!("{}", serde_json::to_string(&status)?);
    Ok(())
}

async fn run_scheduled_job_oneshot(job_id: &str) -> Result<()> {
    let store = QuelStore::open_default()?;
    let jobs = store.list_scheduled_jobs()?;
    if let Some(job) = jobs.into_iter().find(|j| j.id == job_id && j.enabled) {
        println!(
            "Running scheduled job `{}` for {}...",
            job.name, job.bot_handle
        );
    } else {
        println!("Scheduled job `{job_id}` not found or disabled.");
    }
    Ok(())
}

fn run_headless_render_check() -> Result<()> {
    use ratatui::backend::TestBackend;
    let backend = TestBackend::new(120, 36);
    let mut terminal = Terminal::new(backend)?;
    let mut app = App::new_demo();

    let commands = [
        "/home",
        "/team",
        "/chat @builder",
        "/create-bot @growth",
        "/approve",
        "/pty",
        "/board",
        "/vault",
        "/plugins",
        "/skills",
        "/workflows",
        "/market-yourself",
        "/dev-studio",
        "/lab",
        "/providers",
        "/settings",
        "/connect colab",
        "/connect vps",
        "/connect mcp",
        "/create-skill demo-skill",
        "/schedule @growth weekdays at 9am",
        "/lessons",
    ];

    for cmd in commands {
        app.wizard = None;
        app.skill_wizard = None;
        app.schedule_wizard = None;
        app.folder_picker = None;
        app.execute_slash_command(cmd);
        terminal.draw(|f| ui::render(f, &app))?;
    }
    println!(
        "Rendered all {} Quel TUI screens cleanly (120x36).",
        commands.len()
    );
    Ok(())
}

fn provider_key_for_cloud_provider(provider: quel_core::CloudProviderId) -> Option<&'static str> {
    match provider {
        quel_core::CloudProviderId::OpenRouter => Some("openrouter"),
        quel_core::CloudProviderId::GoogleAiStudio => Some("gemini"),
        quel_core::CloudProviderId::CloudflareWorkersAi => Some("cloudflare"),
        quel_core::CloudProviderId::Higgsfield => Some("higgsfield"),
        _ => None,
    }
}

fn provider_key_for_secret_alias(alias: &str) -> Option<String> {
    let lower = alias.trim().to_lowercase();
    if let Some(id) = lower.strip_prefix("custom_provider:") {
        let id = id.trim();
        if !id.is_empty() {
            return Some(id.to_string());
        }
    }
    match lower.as_str() {
        "openrouter_api_key" => Some("openrouter".into()),
        "openai_api_key" => Some("openai".into()),
        "anthropic_api_key" => Some("anthropic".into()),
        "gemini_api_key" => Some("gemini".into()),
        "groq_api_key" => Some("groq".into()),
        "deepseek_api_key" => Some("deepseek".into()),
        "cloudflare_api_token" | "cloudflare_account_id" => Some("cloudflare".into()),
        "higgsfield_api_key" => Some("higgsfield".into()),
        _ => None,
    }
}

/// Event-driven background filesystem watcher for `/watch-downloads`: uses Linux `inotify`
/// (`IN_CLOSE_WRITE | IN_MOVED_TO`) on a blocking worker thread so the TUI loop stays at strictly
/// 0.0% idle CPU with zero polling timers.
fn spawn_downloads_fs_watcher(
    dirs: Vec<std::path::PathBuf>,
    attach_dir: std::path::PathBuf,
    cancel: tokio_util::sync::CancellationToken,
    tx_out: mpsc::UnboundedSender<CoreEvent>,
) {
    tokio::task::spawn_blocking(move || {
        let mut seen = std::collections::HashSet::new();
        for dir in &dirs {
            if let Ok(entries) = std::fs::read_dir(dir) {
                for e in entries.flatten() {
                    let p = e.path();
                    if p.is_file() {
                        seen.insert(p);
                    }
                }
            }
        }

        #[cfg(target_os = "linux")]
        {
            use std::ffi::CString;
            use std::os::unix::ffi::OsStrExt;

            let fd = unsafe { libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK) };
            if fd < 0 {
                return;
            }
            struct FdGuard(libc::c_int);
            impl Drop for FdGuard {
                fn drop(&mut self) {
                    unsafe {
                        libc::close(self.0);
                    }
                }
            }
            let _guard = FdGuard(fd);

            for dir in &dirs {
                if let Ok(c_path) = CString::new(dir.as_os_str().as_bytes()) {
                    let _ = unsafe {
                        libc::inotify_add_watch(
                            fd,
                            c_path.as_ptr(),
                            libc::IN_CLOSE_WRITE | libc::IN_MOVED_TO,
                        )
                    };
                }
            }

            let mut buf = [0u8; 4096];
            while !cancel.is_cancelled() {
                let mut pfd = libc::pollfd {
                    fd,
                    events: libc::POLLIN,
                    revents: 0,
                };
                let ready = unsafe { libc::poll(&mut pfd, 1, 500) };
                if ready <= 0 || cancel.is_cancelled() {
                    continue;
                }
                // Drain queued inotify events
                loop {
                    let n =
                        unsafe { libc::read(fd, buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
                    if n <= 0 {
                        break;
                    }
                }
                let imported =
                    quel_core::scan_watch_folders_for_new_images(&dirs, &attach_dir, &mut seen);
                if let Some(last) = imported.into_iter().last() {
                    let _ = tx_out.send(CoreEvent::WatchedDownloadImage(last));
                }
            }
        }

        #[cfg(not(target_os = "linux"))]
        {
            let _ = (attach_dir, cancel, tx_out, seen);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn cancel_turn_aborts_active_job_and_emits_turn_cancelled() {
        struct DropFlag(std::sync::Arc<std::sync::atomic::AtomicBool>);
        impl Drop for DropFlag {
            fn drop(&mut self) {
                self.0.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        }
        let dropped = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = DropFlag(dropped.clone());
        let job = tokio::spawn(async move {
            let _held = flag; // stands in for the `kill_on_drop` Child
            tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
        });
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut jobs = ActiveJobs::default();
        jobs.track(1, "direct:@a".into(), job.abort_handle());

        // Parallel turns in the same thread must NOT abort each other
        let parallel_a = tokio::spawn(std::future::pending::<()>());
        jobs.track(2, "team".into(), parallel_a.abort_handle());
        let parallel_b = tokio::spawn(std::future::pending::<()>());
        jobs.track(3, "team".into(), parallel_b.abort_handle());
        tokio::task::yield_now().await;
        assert!(
            !parallel_a.is_finished(),
            "turn 2 must not be aborted by turn 3 in same thread"
        );
        assert!(!parallel_b.is_finished(), "turn 3 must stay alive");

        // Cancelling the thread aborts all turns belonging to that thread
        assert!(jobs.cancel("team"));
        assert!(parallel_a.await.unwrap_err().is_cancelled());
        assert!(parallel_b.await.unwrap_err().is_cancelled());

        handle_cancel_turn(&mut jobs, "direct:@a".into(), &tx);
        assert!(job.await.unwrap_err().is_cancelled());
        assert!(
            dropped.load(std::sync::atomic::Ordering::SeqCst),
            "child owner must be dropped"
        );
        assert!(matches!(
            rx.recv().await,
            Some(CoreEvent::TurnCancelled { thread_id }) if thread_id == "direct:@a"
        ));
        assert!(!jobs.cancel("direct:@a"), "already removed");
    }

    #[test]
    fn renders_all_phases_without_panic() {
        run_headless_render_check().expect("headless render check should succeed");
    }
}
