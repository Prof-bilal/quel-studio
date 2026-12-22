use crate::clipboard;
use crate::pool_tracker::PoolTracker;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use quel_core::*;
use quel_mux::Osc7501State;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

static MODEL_SYNC_REQUEST_SEQ: AtomicU64 = AtomicU64::new(1);

/// Monotonic request number shared by TUI-initiated and backend-initiated model syncs.
pub fn next_model_sync_request_id() -> u64 {
    MODEL_SYNC_REQUEST_SEQ.fetch_add(1, Ordering::SeqCst)
}

mod chat;
mod commands;
mod delegation;
mod input;
mod wizard;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MouseTextSelection {
    pub start_col: u16,
    pub start_row: u16,
    pub end_col: u16,
    pub end_row: u16,
    pub dragging: bool,
}

impl MouseTextSelection {
    /// Return normalized `(start, end)` in reading order `(row, col)`.
    pub fn normalized(&self) -> ((u16, u16), (u16, u16)) {
        let a = (self.start_row, self.start_col);
        let b = (self.end_row, self.end_col);
        if a <= b { (a, b) } else { (b, a) }
    }

    pub fn is_non_empty(&self) -> bool {
        self.start_row != self.end_row || self.start_col != self.end_col
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DevStudioTab {
    Brief,
    Bible,
    Storyboard,
    Render,
    Publish,
}

/// Lazy single-frame `ratatui-image` preview cache (max 960x540, dropped on screen leave).
pub struct StudioPreviewCache {
    pub source_path: std::path::PathBuf,
    pub protocol: ratatui_image::protocol::StatefulProtocol,
}

impl StudioPreviewCache {
    pub fn load_capped(path: &std::path::Path) -> Option<Self> {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())?;
        if !matches!(ext.as_str(), "png" | "jpg" | "jpeg") {
            return None;
        }
        let img = image::open(path).ok()?;
        let capped = if img.width() > 960 || img.height() > 540 {
            img.thumbnail(960, 540)
        } else {
            img
        };
        let picker = ratatui_image::picker::Picker::halfblocks();
        let protocol = picker.new_resize_protocol(capped);
        Some(Self {
            source_path: path.to_path_buf(),
            protocol,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DevStudioAssetFilter {
    All,
    Video,
    Image,
}

impl DevStudioAssetFilter {
    pub fn next(self) -> Self {
        match self {
            Self::All => Self::Video,
            Self::Video => Self::Image,
            Self::Image => Self::All,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Video => "Video",
            Self::Image => "Image",
        }
    }

    pub fn matches_kind(self, kind: &str) -> bool {
        let lower = kind.to_lowercase();
        match self {
            Self::All => true,
            Self::Video => {
                lower.contains("mp4") || lower.contains("video") || lower.contains("webm")
            }
            Self::Image => {
                !lower.contains("mp4") && !lower.contains("video") && !lower.contains("webm")
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandPaletteAction {
    OpenModal(Screen),
    SwitchBot(String),
    ToggleSidebar,
    TogglePermissionMode,
    NewThread,
}

#[derive(Debug, Clone)]
pub struct CommandPaletteItem {
    pub label: String,
    pub hint: String,
    pub action: CommandPaletteAction,
}

fn fuzzy_subsequence(query: &str, text: &str) -> bool {
    let mut chars = text.chars();
    query.chars().all(|q| chars.any(|c| c == q))
}

pub fn cloud_provider_for_image_provider(provider: ImageGenProvider) -> Option<CloudProviderId> {
    match provider {
        ImageGenProvider::CloudflareFluxFree => Some(CloudProviderId::CloudflareWorkersAi),
        ImageGenProvider::HuggingFaceFluxFree => Some(CloudProviderId::HuggingFace),
        ImageGenProvider::NanoBananaFlash
        | ImageGenProvider::NanoBananaLite
        | ImageGenProvider::NanoBananaPro => Some(CloudProviderId::GoogleAiStudio),
        ImageGenProvider::AgnesImage21Flash | ImageGenProvider::AgnesImage20Flash => {
            Some(CloudProviderId::AgnesAi)
        }
        ImageGenProvider::FluxKontext => Some(CloudProviderId::FalAi),
        _ => None,
    }
}

/// Guided quick form in `/providers` to add a custom API provider or agent CLI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CustomAddKind {
    ApiProvider,
    AgentCli,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CustomAddStep {
    Kind,
    Id,
    Target,
    Key,
}

#[derive(Debug, Clone)]
pub struct CustomAddForm {
    pub kind: CustomAddKind,
    pub step: CustomAddStep,
    pub id: String,
    pub target: String,
    pub format: quel_core::CustomApiFormat,
    pub key: String,
    pub error: Option<String>,
}

impl CustomAddForm {
    pub fn step_label(&self) -> &'static str {
        match self.step {
            CustomAddStep::Kind => "choose type",
            CustomAddStep::Id => "ID",
            CustomAddStep::Target => {
                if self.kind == CustomAddKind::ApiProvider {
                    "base URL"
                } else {
                    "binary"
                }
            }
            CustomAddStep::Key => "API key",
        }
    }

    pub fn new() -> Self {
        Self {
            kind: CustomAddKind::ApiProvider,
            step: CustomAddStep::Kind,
            id: String::new(),
            target: String::new(),
            format: quel_core::CustomApiFormat::OpenAiCompat,
            key: String::new(),
            error: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ProviderAuthPrompt {
    pub provider: CloudProviderId,
    pub masked_input: String,
    pub secondary_input: String,
    pub editing_secondary: bool,
    pub headless_pkce_verifier: Option<String>,
    pub status_line: String,
}

#[derive(Debug, Clone)]
pub struct DelegationOrigin {
    pub from_thread_id: String,
    pub delegation_id: String,
    pub from_handle: String,
    pub to_handle: String,
}

#[derive(Debug, Clone)]
pub struct ThreadRunState {
    pub thread_id: String,
    pub bot_handle: String,
    pub placeholder_idx: Option<usize>,
    pub spinner_tick: usize,
    pub started_at: std::time::Instant,
    pub runtime_label: String,
    pub thinking_buffer: String,
    pub stream_buffer: String,
    pub tool_calls: Vec<ToolCallRecord>,
    pub tool_started_at: Vec<std::time::Instant>,
    pub delegation_origin: Option<DelegationOrigin>,
    pub is_kickoff: bool,
    /// Backend turn id + token of the run (set by `bind_turn`) so cancel/failure can be targeted per turn.
    pub turn_id: u64,
    pub cancel: Option<CancellationToken>,
    /// Original prepared turn request so Warden egress-block inline cards can retry cleanly.
    pub retry_request: Option<(Box<PendingExecutionApproval>, PermissionMode)>,
    /// Interactive question captured from a headless CLI `question` / `AskUserQuestion` tool call.
    pub captured_ask_card: Option<AskQuestionCard>,
}

impl ThreadRunState {
    pub fn bind_turn(mut self, turn_id: u64, cancel: CancellationToken) -> Self {
        self.turn_id = turn_id;
        self.cancel = Some(cancel);
        self
    }

    pub fn with_retry(mut self, req: PendingExecutionApproval, mode: PermissionMode) -> Self {
        self.retry_request = Some((Box::new(req), mode));
        self
    }

    pub fn with_target(
        mut self,
        thread_id: impl Into<String>,
        bot_handle: impl Into<String>,
        placeholder_idx: Option<usize>,
    ) -> Self {
        self.thread_id = thread_id.into();
        self.bot_handle = bot_handle.into();
        self.placeholder_idx = placeholder_idx;
        self
    }

    pub fn new(
        runtime_label: String,
        delegation_origin: Option<DelegationOrigin>,
        is_kickoff: bool,
    ) -> Self {
        Self {
            thread_id: String::new(),
            bot_handle: String::new(),
            placeholder_idx: None,
            spinner_tick: 0,
            started_at: std::time::Instant::now(),
            runtime_label,
            thinking_buffer: String::new(),
            stream_buffer: String::new(),
            tool_calls: Vec::new(),
            tool_started_at: Vec::new(),
            delegation_origin,
            is_kickoff,
            turn_id: 0,
            cancel: None,
            retry_request: None,
            captured_ask_card: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct CachedMessageRender {
    pub body_len: usize,
    pub body_hash: u64,
    pub thinking_expanded: bool,
    pub tools_len: usize,
    pub duration_ms: Option<u64>,
    pub width: u16,
    pub lines: Vec<ratatui::text::Line<'static>>,
    pub wrapped_height: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingQuickSpawn {
    pub handle: String,
    pub prompt: String,
    pub thread_id: String,
}

#[derive(Debug, Clone)]
pub enum PendingActionKind {
    FileEdit {
        path: String,
        diff_preview: String,
    },
    ShellCommand {
        command: String,
    },
    CreatePrivilegedBot {
        bot: Box<Bot>,
        warden_yaml: String,
        access_tag: String,
    },
    WardenEgressBlocked {
        host: String,
        runtime: String,
        project_key: String,
        retry_request: Option<(Box<PendingExecutionApproval>, PermissionMode)>,
    },
}

#[derive(Debug, Clone)]
pub struct PendingActionApproval {
    pub thread_id: String,
    pub bot_handle: String,
    pub kind: PendingActionKind,
    /// 0-based highlighted option in the 3-choice inline approval card.
    pub selected: usize,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SessionAllowlist {
    pub allow_edits: bool,
    pub allowed_command_prefixes: Vec<String>,
}

pub fn is_dangerous_command(cmd: &str) -> bool {
    let trimmed = cmd.trim();
    if trimmed.contains("&&")
        || trimmed.contains("||")
        || trimmed.contains(';')
        || trimmed.contains('|')
        || trimmed.contains("$(")
        || trimmed.contains('`')
    {
        return true;
    }
    let first = trimmed.split_whitespace().next().unwrap_or("");
    let bin = std::path::Path::new(first)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(first);
    matches!(
        bin,
        "rm" | "rmdir"
            | "sudo"
            | "su"
            | "dd"
            | "mkfs"
            | "fdisk"
            | "chmod"
            | "chown"
            | "shutdown"
            | "reboot"
            | "kill"
            | "pkill"
            | "killall"
    )
}

/// Extract a scoped command prefix (e.g. `cargo test --workspace` -> `cargo test`, `ls -la` -> `ls`)
/// for session allowlisting. Returns `None` for dangerous/chained commands so they are never wildcard-unlocked.
pub fn command_prefix_for_allowlist(cmd: &str) -> Option<String> {
    if is_dangerous_command(cmd) {
        return None;
    }
    let mut parts = cmd.split_whitespace();
    let first = parts.next()?;
    if let Some(second) = parts.next()
        && !second.starts_with('-')
        && !second.contains('/')
        && !second.contains("://")
    {
        Some(format!("{first} {second}"))
    } else {
        Some(first.to_string())
    }
}

impl SessionAllowlist {
    pub fn is_command_allowed(&self, cmd: &str) -> bool {
        if is_dangerous_command(cmd) {
            return false;
        }
        let trimmed = cmd.trim();
        self.allowed_command_prefixes
            .iter()
            .any(|prefix| trimmed == prefix || trimmed.starts_with(&format!("{prefix} ")))
    }

    pub fn allow_command_prefix(&mut self, cmd: &str) -> Option<String> {
        let prefix = command_prefix_for_allowlist(cmd)?;
        if !self.allowed_command_prefixes.contains(&prefix) {
            self.allowed_command_prefixes.push(prefix.clone());
        }
        Some(prefix)
    }

    pub fn is_allowed(&self, mode: PermissionMode, kind: &PendingActionKind) -> bool {
        if matches!(
            kind,
            PendingActionKind::CreatePrivilegedBot { .. }
                | PendingActionKind::WardenEgressBlocked { .. }
        ) {
            return false;
        }
        match mode {
            PermissionMode::Plan => false,
            PermissionMode::FullAccess => true,
            PermissionMode::AutoAcceptEdits => match kind {
                PendingActionKind::FileEdit { .. } => true,
                PendingActionKind::ShellCommand { command } => self.is_command_allowed(command),
                PendingActionKind::CreatePrivilegedBot { .. }
                | PendingActionKind::WardenEgressBlocked { .. } => false,
            },
            PermissionMode::Manual => match kind {
                PendingActionKind::FileEdit { .. } => self.allow_edits,
                PendingActionKind::ShellCommand { command } => self.is_command_allowed(command),
                PendingActionKind::CreatePrivilegedBot { .. }
                | PendingActionKind::WardenEgressBlocked { .. } => false,
            },
        }
    }
}

#[derive(Debug, Clone)]
pub struct PendingExecutionApproval {
    pub thread_id: String,
    pub bot_handle: String,
    pub runtime: String,
    pub model: String,
    pub effort: String,
    pub cwd: std::path::PathBuf,
    pub system_prompt: String,
    pub user_prompt: String,
    pub original_text: String,
    pub delegation_origin: Option<DelegationOrigin>,
    pub is_kickoff: bool,
}

#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant)]
pub enum BackendDispatch {
    ChatTurn {
        turn_id: u64,
        cancel: CancellationToken,
        thread_id: String,
        bot_handle: String,
        runtime: String,
        model: String,
        effort: String,
        /// Bot worktree: always the spawned CLI's `current_dir`.
        worktree: std::path::PathBuf,
        /// Per-bot least-privilege policy (`WardenPolicySpec::for_bot`).
        warden_policy: WardenPolicySpec,
        /// Explicit user opt-in (`--allow-unsandboxed`) to run on the host when warden is unavailable.
        allow_unsandboxed: bool,
        sandbox_network_mode: SandboxNetworkMode,
        permission_mode: PermissionMode,
        system_prompt: String,
        user_prompt: String,
        /// Saved CLI session ID for Turn 2+ (`--session` for opencode, `--resume` for claude).
        resume_session: Option<String>,
    },
    /// Abort the running job of `thread_id` (drops the child process; `kill_on_drop` + group kill).
    CancelTurn {
        thread_id: String,
    },
    SyncModels {
        provider: String,
        request_id: u64,
    },
    SyncAllModels {
        requests: Vec<(String, u64)>,
    },
    ProbeColab,
    DiscoverTailscale,
    SaveSecret {
        alias: String,
        value: String,
    },
    GenerateImage {
        turn_id: u64,
        cancel: CancellationToken,
        thread_id: String,
        prompt: String,
        provider: ImageGenProvider,
        out_dir: std::path::PathBuf,
        reference_images: Vec<std::path::PathBuf>,
        aspect_ratio: Option<String>,
    },
    StartOpenRouterPkce {
        cancel: CancellationToken,
    },
    CompleteHeadlessOpenRouter {
        code: String,
        verifier: String,
    },
    ValidateAndSaveProviderKey {
        provider: CloudProviderId,
        secret: String,
        secondary: Option<String>,
        cancel: CancellationToken,
    },
    DetectWranglerAccountId,
    BootstrapColabCli {
        cancel: CancellationToken,
    },
    ProbeCloudKeyStatuses,
    DeleteProviderKey {
        provider: CloudProviderId,
    },
    ReadClipboard {
        attach_dir: std::path::PathBuf,
        try_image: bool,
    },
    SetWatchDownloads {
        enabled: bool,
        dirs: Vec<std::path::PathBuf>,
        attach_dir: std::path::PathBuf,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComposerPopupKind {
    Slash,
    AtTrigger, // triggered by `@`, `@pro`, `@mod`, `@eff`
    Skill,     // triggered by `$`
    Provider,  // triggered by `@provider`
    Model,     // triggered by `@model`
    Effort,    // triggered by `@effort`
}

#[derive(Debug, Clone)]
pub struct PopupOption {
    pub value: String,
    pub hint: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusPane {
    Sidebar,
    Main,
    Composer,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SidebarNode {
    Section {
        id: &'static str,
        label: &'static str,
    },
    Project {
        name: String,
    },
    Bot {
        handle: String,
        pool: PoolState,
    },
    Playground {
        session_id: String,
        title: String,
        alive: bool,
        unread: bool,
    },
}

/// Visible marker appended to a partial reply when the user cancels a running turn.
pub const CANCELLED_TAG: &str = "⏹ Cancelled by user";

fn tag_cancelled(last: &mut ChatMessage) {
    if last.body.trim().is_empty()
        || (last.body.starts_with("(running ") && last.body.ends_with("...)"))
    {
        last.body = CANCELLED_TAG.into();
    } else if !last.body.trim_end().ends_with(CANCELLED_TAG) {
        last.body.push_str("\n\n");
        last.body.push_str(CANCELLED_TAG);
    }
}

pub const FOOTER_TIPS: &[&str] = &[
    "Tip: Shift+Tab switches permission mode · Ctrl+V pastes screenshots · @bot joins mid-chat · /thread new to branch",
    "Tip: Press t in chat to expand/collapse Thinking & tool pills · y copies · c copies code",
    "Tip: Shift+Enter / Alt+Enter inserts a newline · Enter sends · /clear resets thread",
    "Tip: /connect for Colab GPU & VPS · /lab for ModelCheck A/B · /help for all shortcuts",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposerAttachment {
    pub label: String,
    pub path: std::path::PathBuf,
}

pub struct App {
    pub state: QuelState,
    pub focus: FocusPane,
    pub should_quit: bool,

    // Sidebar tree state
    pub sidebar_cursor: usize,
    pub collapsed_sections: Vec<&'static str>,

    // Composer & inline popup state (/, $, @provider, @model, @effort)
    pub composer_lines: Vec<String>,
    pub composer_row: usize,
    pub composer_attachments: Vec<ComposerAttachment>,
    pub attachment_seq: usize,
    pub attachment_chip_rects: std::cell::RefCell<Vec<ratatui::layout::Rect>>,
    pub tip_index: usize,
    pub slash_popup_open: bool,
    pub popup_kind: ComposerPopupKind,
    pub slash_selected: usize,
    pub slash_explicitly_selected: bool,
    pub pending_destructive_command: Option<String>,
    pub pending_quick_spawn: Option<PendingQuickSpawn>,

    // Active chat bot / project / provider / model / effort controls
    pub active_project_idx: usize,
    pub active_bot: Option<String>,
    pub active_provider: String,
    pub active_model: String,
    pub active_effort: String,
    pub permission_mode: PermissionMode,
    pub sandbox_network_mode: SandboxNetworkMode,
    pub session_allowlist: SessionAllowlist,
    pub pending_action_approval: Option<PendingActionApproval>,
    pub pending_egress_queue: std::collections::VecDeque<PendingActionApproval>,
    pub workspace_warden_allow_hosts: std::collections::HashMap<(String, String), Vec<String>>,
    pub synced_models: std::collections::HashMap<String, Vec<String>>,
    /// Concise model-sync warning per provider, shown in `/providers`.
    pub model_sync_warnings: std::collections::HashMap<String, String>,
    /// Concise source counts per provider, shown in `/providers`.
    pub model_sync_summaries: std::collections::HashMap<String, String>,
    /// Latest applied sync request number per provider; older replies are ignored.
    pub model_sync_last_applied: std::collections::HashMap<String, u64>,
    /// Guided `[a] Add Custom Provider / CLI` form state.
    pub custom_add_form: Option<CustomAddForm>,
    pub sidebar_open: bool,

    // Multi-session concurrent background PTY playground manager (replaces blocking TTY handoff)
    pub pty_manager: crate::pty_manager::PtyManager,

    // Modals & split pane
    pub help_open: bool,
    /// Utility screen shown as a floating modal over the chat canvas.
    pub active_modal: Option<Screen>,
    pub command_palette_open: bool,
    pub command_palette_query: String,
    pub command_palette_selected: usize,
    pub wizard: Option<CreateBotWizard>,
    pub skill_wizard: Option<CreateSkillWizard>,
    pub schedule_wizard: Option<ScheduleWizard>,
    pub mcp_connect_modal: Option<McpConnectModal>,
    pub provider_auth_prompt: Option<ProviderAuthPrompt>,
    pub folder_picker: Option<FolderPickerState>,
    pub connect: ConnectState,
    pub lessons: Vec<Qlesson>,
    pub lesson_domain_idx: usize,
    pub studio_image_provider: ImageGenProvider,
    pub studio_video_provider: VideoGenProvider,
    pub studio_tab: DevStudioTab,
    pub studio_asset_filter: DevStudioAssetFilter,
    pub studio_key_cursor: usize,
    pub studio_project: quel_core::StudioProject,
    pub studio_aspect_9x16: bool,
    pub studio_selected_shot: usize,
    pub studio_preview_cache: std::cell::RefCell<Option<StudioPreviewCache>>,
    pub watch_downloads_enabled: bool,
    pub last_watched_image: Option<std::path::PathBuf>,
    pub connected_cloud_providers: std::collections::HashSet<CloudProviderId>,
    /// Native HTTP providers whose API key was found in the OS keychain (`openai`, `anthropic`, ...).
    pub native_keychain_providers: std::collections::HashSet<String>,
    pub split_pty_open: bool,
    pub active_pty_idx: usize,

    // List cursors for screens
    pub main_scroll: u16,
    pub last_max_scroll: std::cell::Cell<u16>,
    pub auto_follow: bool,
    pub list_cursor: usize,

    // Clickable mouse hit-boxes (populated during ui::render)
    pub btn_wizard_browse: std::cell::Cell<Option<ratatui::layout::Rect>>,
    pub btn_sidebar_add_project: std::cell::Cell<Option<ratatui::layout::Rect>>,
    pub btn_folder_choose: std::cell::Cell<Option<ratatui::layout::Rect>>,
    pub folder_list_rect: std::cell::Cell<Option<ratatui::layout::Rect>>,
    pub composer_rect: std::cell::Cell<Option<ratatui::layout::Rect>>,
    pub main_rect: std::cell::Cell<Option<ratatui::layout::Rect>>,
    pub sidebar_rect: std::cell::Cell<Option<ratatui::layout::Rect>>,

    // Phase 1 real backend wiring (None in --demo mode)
    pub store: Option<QuelStore>,
    pub dispatch_tx: Option<mpsc::UnboundedSender<BackendDispatch>>,
    pub studio_assets_tx: Option<mpsc::UnboundedSender<Vec<StudioAsset>>>,
    pub first_run_setup: bool,

    // Running / Thinking animation state (derived strictly from `thread_runs` -> 0.0% idle CPU, zero drift)
    pub spinner_tick: usize,
    pub turn_seq: u64,
    pub active_turn_ids: std::collections::HashSet<u64>,
    pub active_turn_tokens: Vec<CancellationToken>,
    pub pending_osc_7501: Option<Osc7501State>,
    pub toast_expires_at: Option<std::time::Instant>,

    // Per-turn parallel run state keyed by `turn_id` (so parallel `@a @b` in the same thread never collide),
    // per-thread message cache, unread badges, project scan cache & delegation jump target
    pub thread_runs: std::collections::HashMap<u64, ThreadRunState>,
    // Saved CLI resume session IDs keyed by `(thread_id, bot_handle)`.
    pub cli_session_ids: std::collections::HashMap<(String, String), String>,
    pub thread_messages_cache: std::collections::HashMap<String, Vec<ChatMessage>>,
    pub markdown_render_cache:
        std::cell::RefCell<std::collections::HashMap<(String, usize), CachedMessageRender>>,
    pub project_scan_cache:
        std::collections::HashMap<std::path::PathBuf, quel_core::ProjectScanSummary>,
    pub thread_artifacts_cache: std::collections::HashMap<String, Vec<ThreadArtifact>>,
    pub last_dispatched_image_meta: std::collections::HashMap<String, (String, String, String)>,
    pub unread_threads: std::collections::HashSet<String>,
    pub workspace_threads: Vec<WorkspaceThread>,
    pub active_thread_idx: usize,
    pub thread_switcher_open: bool,
    pub thread_switcher_cursor: usize,
    pub last_delegation_target: Option<String>,
    pub pending_image_gen_queue: std::collections::VecDeque<(String, QuelImageGenRequest)>,
    pub sequential_bot_queue: std::collections::VecDeque<(String, String, String)>,

    // Mouse drag selection, Alt+M / F2 toggle & 3-layer clipboard copy
    pub mouse_capture_enabled: bool,
    pub pending_mouse_capture_toggle: Option<bool>,
    pub pending_clipboard_copy: Option<String>,
    pub mouse_selection: Option<MouseTextSelection>,
    pub main_pane_rendered_lines: std::cell::RefCell<Vec<String>>,

    // Security / reliability state
    pub allow_unsandboxed: bool,
    /// `Some(true)` = `warden doctor` READY, `Some(false)` = unavailable (UNSANDBOXED banner), `None` = probing / demo.
    pub warden_ready: Option<bool>,
    /// Live `quel-mux` Hot/Warm/Cold tracker (None in --demo mode).
    pub pool: Option<PoolTracker>,
}

impl App {
    #[cfg(test)]
    pub fn new() -> Self {
        Self::new_demo()
    }

    pub fn new_demo() -> Self {
        Self {
            state: QuelState::mock(),
            focus: FocusPane::Composer,
            should_quit: false,
            sidebar_cursor: 0,
            collapsed_sections: Vec::new(),
            composer_lines: vec![String::new()],
            composer_row: 0,
            composer_attachments: Vec::new(),
            attachment_seq: 0,
            attachment_chip_rects: std::cell::RefCell::new(Vec::new()),
            tip_index: 0,
            slash_popup_open: false,
            popup_kind: ComposerPopupKind::Slash,
            slash_selected: 0,
            slash_explicitly_selected: false,
            pending_destructive_command: None,
            pending_quick_spawn: None,
            active_project_idx: 0,
            active_bot: Some("@builder".into()),
            active_provider: "claude".into(),
            active_model: "claude-sonnet-4-6".into(),
            active_effort: "high".into(),
            permission_mode: PermissionMode::AutoAcceptEdits,
            sandbox_network_mode: SandboxNetworkMode::Dev,
            session_allowlist: SessionAllowlist::default(),
            pending_action_approval: None,
            pending_egress_queue: std::collections::VecDeque::new(),
            workspace_warden_allow_hosts: std::collections::HashMap::new(),
            synced_models: std::collections::HashMap::new(),
            model_sync_warnings: std::collections::HashMap::new(),
            model_sync_summaries: std::collections::HashMap::new(),
            model_sync_last_applied: std::collections::HashMap::new(),
            custom_add_form: None,
            sidebar_open: true,
            pty_manager: crate::pty_manager::PtyManager::default(),
            help_open: false,
            active_modal: None,
            command_palette_open: false,
            command_palette_query: String::new(),
            command_palette_selected: 0,
            wizard: None,
            skill_wizard: None,
            schedule_wizard: None,
            mcp_connect_modal: None,
            provider_auth_prompt: None,
            folder_picker: None,
            connect: ConnectState::default(),
            lessons: starter_lessons(),
            lesson_domain_idx: 0,
            studio_image_provider: ImageGenProvider::PollinationsFluxFree,
            studio_video_provider: VideoGenProvider::HyperFrames,
            studio_tab: DevStudioTab::Render,
            studio_asset_filter: DevStudioAssetFilter::All,
            studio_key_cursor: 0,
            studio_project: quel_core::StudioProject::new("@marketing", "launch-reel"),
            studio_aspect_9x16: false,
            studio_selected_shot: 0,
            studio_preview_cache: std::cell::RefCell::new(None),
            watch_downloads_enabled: false,
            last_watched_image: None,
            connected_cloud_providers: std::collections::HashSet::new(),
            native_keychain_providers: std::collections::HashSet::new(),
            split_pty_open: false,
            active_pty_idx: 0,
            main_scroll: 0,
            last_max_scroll: std::cell::Cell::new(0),
            auto_follow: true,
            list_cursor: 0,
            btn_wizard_browse: std::cell::Cell::new(None),
            btn_sidebar_add_project: std::cell::Cell::new(None),
            btn_folder_choose: std::cell::Cell::new(None),
            folder_list_rect: std::cell::Cell::new(None),
            composer_rect: std::cell::Cell::new(None),
            main_rect: std::cell::Cell::new(None),
            sidebar_rect: std::cell::Cell::new(None),
            store: None,
            dispatch_tx: None,
            studio_assets_tx: None,
            first_run_setup: false,
            spinner_tick: 0,
            turn_seq: 0,
            active_turn_ids: std::collections::HashSet::new(),
            active_turn_tokens: Vec::new(),
            pending_osc_7501: None,
            toast_expires_at: None,
            thread_runs: std::collections::HashMap::new(),
            cli_session_ids: std::collections::HashMap::new(),
            thread_messages_cache: std::collections::HashMap::new(),
            markdown_render_cache: std::cell::RefCell::new(std::collections::HashMap::new()),
            project_scan_cache: std::collections::HashMap::new(),
            thread_artifacts_cache: std::collections::HashMap::new(),
            last_dispatched_image_meta: std::collections::HashMap::new(),
            unread_threads: std::collections::HashSet::new(),
            workspace_threads: vec![WorkspaceThread {
                id: "default".into(),
                project_path: ".".into(),
                default_bot_handle: "@builder".into(),
                title: "default".into(),
                created_at: 0,
                updated_at: 0,
            }],
            active_thread_idx: 0,
            thread_switcher_open: false,
            thread_switcher_cursor: 0,
            last_delegation_target: None,
            pending_image_gen_queue: std::collections::VecDeque::new(),
            sequential_bot_queue: std::collections::VecDeque::new(),
            mouse_capture_enabled: true,
            pending_mouse_capture_toggle: None,
            pending_clipboard_copy: None,
            mouse_selection: None,
            main_pane_rendered_lines: std::cell::RefCell::new(Vec::new()),
            allow_unsandboxed: false,
            warden_ready: None,
            pool: None,
        }
    }

    pub fn new_live(store: QuelStore, dispatch_tx: mpsc::UnboundedSender<BackendDispatch>) -> Self {
        let mut state = QuelState::empty_live();
        state.runtimes = probe_local_runtimes();
        state.providers = build_live_providers(&state.runtimes);
        state.skills = scan_local_skills();
        let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
        state.studio_assets = scan_local_media_assets(&cwd);
        let saved_mcp_ids = store.list_enabled_mcp_ids().unwrap_or_default();
        let default_connect = ConnectState {
            connected_mcps: saved_mcp_ids.clone(),
            ..Default::default()
        };
        state.plugins = CURATED_MCP_CATALOG
            .iter()
            .map(|entry| {
                let enabled = saved_mcp_ids.iter().any(|id| id == entry.id);
                catalog_entry_to_plugin(entry, enabled)
            })
            .collect();

        let saved_sandbox_mode = load_sandbox_network_mode(&store);
        let default_provider = state
            .providers
            .first()
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "ollama".into());
        let default_model = default_model_for_provider(&default_provider).to_string();

        if let Ok(saved_bots) = store.list_bots() {
            if let Some(proj) = state.projects.first_mut() {
                proj.active_bots = saved_bots.len();
            }
            state.bots = saved_bots;
        }
        if let Ok(saved_msgs) = store.list_messages("team", 100) {
            state.team_messages = saved_msgs;
        }
        if let Ok(saved_jobs) = store.list_scheduled_jobs() {
            for job in saved_jobs {
                state.workflows.push(WorkflowLoop {
                    name: job.name,
                    owner: job.bot_handle,
                    schedule: job.on_calendar,
                    objective: job.prompt,
                    last_run: "systemd timer".into(),
                    active: job.enabled,
                });
            }
        }
        if let Ok(saved_approvals) = store.list_approvals() {
            state.approvals = saved_approvals;
        }

        let first_run_setup = state.bots.is_empty();
        state.status_toast = Some(if first_run_setup {
            "First run: Press [1] Quick-Create @builder, [2] /create-bot Wizard, or [r] Rescan"
                .into()
        } else {
            format!(
                "Live mode · {} · {} bots · /create-bot to add",
                store.db_path().display(),
                state.bots.len()
            )
        });

        let config_warnings = quel_core::load_custom_registry().warnings;
        if !config_warnings.is_empty() {
            state.status_toast = Some(format!("Config warning: {}", config_warnings.join("; ")));
        }
        let active_proj_path = state
            .projects
            .first()
            .map(|p| p.path.clone())
            .unwrap_or_else(|| ".".into());
        let default_bot_for_thread = state
            .bots
            .first()
            .map(|b| b.handle.clone())
            .unwrap_or_else(|| "@builder".into());
        let cli_session_ids = store.list_cli_session_ids().unwrap_or_default();
        let mut workspace_threads = store
            .list_workspace_threads(&active_proj_path)
            .unwrap_or_default();
        if workspace_threads.is_empty()
            && let Ok(t) =
                store.ensure_default_workspace_thread(&active_proj_path, &default_bot_for_thread)
        {
            workspace_threads.push(t);
        }
        let saved_permission_mode = store
            .get_setting("permission_mode")
            .ok()
            .flatten()
            .and_then(|s| PermissionMode::from_str_loose(&s))
            .unwrap_or(PermissionMode::AutoAcceptEdits);
        let saved_studio_image_provider = store
            .get_setting("studio_image_provider")
            .ok()
            .flatten()
            .and_then(|s| ImageGenProvider::from_str_loose(&s))
            .unwrap_or(ImageGenProvider::PollinationsFluxFree);
        let saved_studio_video_provider = store
            .get_setting("studio_video_provider")
            .ok()
            .flatten()
            .and_then(|s| VideoGenProvider::from_str_loose(&s))
            .unwrap_or(VideoGenProvider::HyperFrames);
        let saved_last_bot = store.get_setting("last_active_bot").ok().flatten();
        let initial_bot_obj = saved_last_bot
            .as_deref()
            .and_then(|h| state.bots.iter().find(|b| b.handle == h))
            .or_else(|| state.bots.first());

        let (initial_bot, initial_provider, initial_model, initial_effort) =
            if let Some(bot) = initial_bot_obj {
                let prov = if !bot.provider.trim().is_empty() {
                    bot.provider.clone()
                } else {
                    bot.runtime.clone()
                };
                let mdl = if !bot.model.trim().is_empty() {
                    bot.model.clone()
                } else {
                    default_model_for_provider(&prov).to_string()
                };
                let eff = if !bot.effort.trim().is_empty() {
                    bot.effort.clone()
                } else {
                    "high".to_string()
                };
                (Some(bot.handle.clone()), prov, mdl, eff)
            } else {
                let prov = store
                    .get_setting("last_provider")
                    .ok()
                    .flatten()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(default_provider);
                let mdl = store
                    .get_setting("last_model")
                    .ok()
                    .flatten()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(default_model);
                let eff = store
                    .get_setting("last_effort")
                    .ok()
                    .flatten()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| "high".into());
                (None, prov, mdl, eff)
            };

        Self {
            state,
            focus: if first_run_setup {
                FocusPane::Main
            } else {
                FocusPane::Composer
            },
            should_quit: false,
            sidebar_cursor: 0,
            collapsed_sections: Vec::new(),
            composer_lines: vec![String::new()],
            composer_row: 0,
            composer_attachments: Vec::new(),
            attachment_seq: 0,
            attachment_chip_rects: std::cell::RefCell::new(Vec::new()),
            tip_index: 0,
            slash_popup_open: false,
            popup_kind: ComposerPopupKind::Slash,
            slash_selected: 0,
            slash_explicitly_selected: false,
            pending_destructive_command: None,
            pending_quick_spawn: None,
            active_project_idx: 0,
            active_bot: initial_bot,
            active_provider: initial_provider,
            active_model: initial_model,
            active_effort: initial_effort,
            permission_mode: saved_permission_mode,
            sandbox_network_mode: saved_sandbox_mode,
            session_allowlist: SessionAllowlist::default(),
            pending_action_approval: None,
            pending_egress_queue: std::collections::VecDeque::new(),
            workspace_warden_allow_hosts: std::collections::HashMap::new(),
            synced_models: std::collections::HashMap::new(),
            model_sync_warnings: std::collections::HashMap::new(),
            model_sync_summaries: std::collections::HashMap::new(),
            model_sync_last_applied: std::collections::HashMap::new(),
            custom_add_form: None,
            sidebar_open: true,
            pty_manager: crate::pty_manager::PtyManager::default(),
            help_open: false,
            active_modal: None,
            command_palette_open: false,
            command_palette_query: String::new(),
            command_palette_selected: 0,
            wizard: None,
            skill_wizard: None,
            schedule_wizard: None,
            mcp_connect_modal: None,
            provider_auth_prompt: None,
            folder_picker: None,
            connect: default_connect,
            lessons: starter_lessons(),
            lesson_domain_idx: 0,
            studio_image_provider: saved_studio_image_provider,
            studio_video_provider: saved_studio_video_provider,
            studio_tab: DevStudioTab::Render,
            studio_asset_filter: DevStudioAssetFilter::All,
            studio_key_cursor: 0,
            studio_project: quel_core::StudioProject::new("@marketing", "launch-reel"),
            studio_aspect_9x16: false,
            studio_selected_shot: 0,
            studio_preview_cache: std::cell::RefCell::new(None),
            watch_downloads_enabled: false,
            last_watched_image: None,
            connected_cloud_providers: std::collections::HashSet::new(),
            native_keychain_providers: std::collections::HashSet::new(),
            split_pty_open: false,
            active_pty_idx: 0,
            main_scroll: 0,
            last_max_scroll: std::cell::Cell::new(0),
            auto_follow: true,
            list_cursor: 0,
            btn_wizard_browse: std::cell::Cell::new(None),
            btn_sidebar_add_project: std::cell::Cell::new(None),
            btn_folder_choose: std::cell::Cell::new(None),
            folder_list_rect: std::cell::Cell::new(None),
            composer_rect: std::cell::Cell::new(None),
            main_rect: std::cell::Cell::new(None),
            sidebar_rect: std::cell::Cell::new(None),
            store: Some(store),
            dispatch_tx: Some(dispatch_tx),
            studio_assets_tx: None,
            first_run_setup,
            spinner_tick: 0,
            turn_seq: 0,
            active_turn_ids: std::collections::HashSet::new(),
            active_turn_tokens: Vec::new(),
            pending_osc_7501: None,
            toast_expires_at: None,
            thread_runs: std::collections::HashMap::new(),
            cli_session_ids,
            thread_messages_cache: std::collections::HashMap::new(),
            markdown_render_cache: std::cell::RefCell::new(std::collections::HashMap::new()),
            project_scan_cache: std::collections::HashMap::new(),
            thread_artifacts_cache: std::collections::HashMap::new(),
            last_dispatched_image_meta: std::collections::HashMap::new(),
            unread_threads: std::collections::HashSet::new(),
            workspace_threads,
            active_thread_idx: 0,
            thread_switcher_open: false,
            thread_switcher_cursor: 0,
            last_delegation_target: None,
            pending_image_gen_queue: std::collections::VecDeque::new(),
            sequential_bot_queue: std::collections::VecDeque::new(),
            mouse_capture_enabled: true,
            pending_mouse_capture_toggle: None,
            pending_clipboard_copy: None,
            mouse_selection: None,
            main_pane_rendered_lines: std::cell::RefCell::new(Vec::new()),
            allow_unsandboxed: false,
            warden_ready: None,
            pool: Some(PoolTracker::new()),
        }
    }

    pub fn start_cloud_provider_auth(&mut self, provider: CloudProviderId) {
        let spec = provider_auth_spec(provider);
        match spec.auth_kind {
            ProviderAuthKind::OAuthPkce => {
                if let Some(tx) = self.dispatch_tx.clone() {
                    let (_tid, cancel) = self.allocate_turn_token();
                    let _ = tx.send(BackendDispatch::StartOpenRouterPkce { cancel });
                    self.state.status_toast = Some(
                        "Opening OpenRouter 1-Click OAuth PKCE in browser (Esc to cancel)..."
                            .into(),
                    );
                } else {
                    self.provider_auth_prompt = Some(ProviderAuthPrompt {
                        provider,
                        masked_input: String::new(),
                        secondary_input: String::new(),
                        editing_secondary: false,
                        headless_pkce_verifier: None,
                        status_line:
                            "Demo mode: paste OpenRouter key or run in live mode for 1-Click PKCE"
                                .into(),
                    });
                }
            }
            ProviderAuthKind::DeepLinkApiKey | ProviderAuthKind::DeepLinkApiKeyAndAccountId => {
                let _ = open_provider_key_page(provider);
                if provider == CloudProviderId::CloudflareWorkersAi
                    && let Some(tx) = &self.dispatch_tx
                {
                    let _ = tx.send(BackendDispatch::DetectWranglerAccountId);
                }
                self.provider_auth_prompt = Some(ProviderAuthPrompt {
                    provider,
                    masked_input: String::new(),
                    secondary_input: String::new(),
                    editing_secondary: false,
                    headless_pkce_verifier: None,
                    status_line: format!(
                        "Opened {} · paste key below (stored strictly in OS keychain)",
                        spec.deep_link_url
                    ),
                });
            }
            ProviderAuthKind::ColabBootstrap => {
                let plan = ColabBootstrapPlan::detect();
                if plan.has_colab {
                    let (bin, args) = colab_auth_command();
                    let args_vec: Vec<String> = args.into_iter().map(String::from).collect();
                    self.spawn_playground("colab", bin, args_vec);
                } else if let Some(tx) = self.dispatch_tx.clone() {
                    let (_tid, cancel) = self.allocate_turn_token();
                    let _ = tx.send(BackendDispatch::BootstrapColabCli { cancel });
                    self.state.status_toast = Some(format!(
                        "Installing google-colab-cli via `{}`...",
                        plan.install_cmd.0
                    ));
                } else {
                    self.state.status_toast = Some(format!(
                        "Install Colab CLI: `{} {}` then `colab login`",
                        plan.install_cmd.0,
                        plan.install_cmd.1.join(" ")
                    ));
                }
            }
        }
    }

    pub fn active_project(&self) -> Option<&Project> {
        self.state
            .projects
            .get(self.active_project_idx)
            .or_else(|| self.state.projects.first())
    }

    pub fn active_project_dir(&self) -> std::path::PathBuf {
        if let Some(proj) = self.active_project() {
            let p = std::path::PathBuf::from(&proj.path);
            if p.is_dir() {
                return p;
            }
        }
        std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."))
    }

    pub fn select_project_by_name(&mut self, name: &str) {
        if let Some(idx) = self.state.projects.iter().position(|p| p.name == name) {
            self.active_project_idx = idx;
        }
        self.reload_workspace_threads_for_active_project();
        self.refresh_studio_assets();
    }

    pub fn reload_workspace_threads_for_active_project(&mut self) {
        let proj_path = self.active_project_dir().to_string_lossy().into_owned();
        let default_bot = self
            .resolved_active_bot()
            .unwrap_or_else(|| "@builder".to_string());
        if let Some(store) = &self.store {
            let mut threads = store.list_workspace_threads(&proj_path).unwrap_or_default();
            if threads.is_empty()
                && let Ok(t) = store.ensure_default_workspace_thread(&proj_path, &default_bot)
            {
                threads.push(t);
            }
            self.workspace_threads = threads;
        } else {
            self.workspace_threads = vec![WorkspaceThread {
                id: "default".into(),
                project_path: proj_path,
                default_bot_handle: default_bot,
                title: "default".into(),
                created_at: 0,
                updated_at: 0,
            }];
        }
        self.active_thread_idx = 0;
        self.thread_switcher_cursor = 0;
    }

    pub fn filtered_studio_assets(&self) -> Vec<&StudioAsset> {
        self.state
            .studio_assets
            .iter()
            .filter(|a| self.studio_asset_filter.matches_kind(&a.kind))
            .collect()
    }

    /// Bot handles currently running a turn (in either their `direct:<handle>` or a shared thread).
    pub fn running_bot_handles(&self) -> std::collections::HashSet<String> {
        let mut out = std::collections::HashSet::new();
        for run in self.thread_runs.values() {
            if !run.bot_handle.is_empty() {
                out.insert(run.bot_handle.clone());
            }
            if let Some(h) = run.thread_id.strip_prefix("direct:") {
                out.insert(h.to_string());
            }
        }
        out
    }

    /// Reconcile `quel-mux` Hot/Warm/Cold tiers with real running threads and copy them (plus
    /// measured RSS) onto the sidebar `Bot` rows. No-op in demo mode. Returns `true` if tiers changed.
    pub fn reconcile_pool(&mut self) -> bool {
        let running = self.running_bot_handles();
        let Some(pool) = self.pool.as_mut() else {
            return false;
        };
        let changed = pool.reconcile(&self.state.bots, &running, std::time::Instant::now());
        pool.apply_to_bots(&mut self.state.bots);
        changed
    }

    /// Return `(bot_handle, pid)` pairs for in-flight workers so RSS sampling runs off-thread.
    pub fn in_flight_pool_pids(&self) -> Vec<(String, u32)> {
        self.pool
            .as_ref()
            .map(|p| p.in_flight_pids())
            .unwrap_or_default()
    }

    /// Apply off-thread `/proc` RSS/PSS readings onto the sidebar `Bot` rows.
    pub fn apply_pool_rss_samples(&mut self, samples: &[(String, f32)]) -> bool {
        let Some(pool) = self.pool.as_mut() else {
            return false;
        };
        let changed = pool.apply_rss_samples(samples);
        pool.apply_to_bots(&mut self.state.bots);
        changed
    }

    pub fn record_turn_pid(&mut self, thread_id: &str, pid: u32) {
        if let (Some(pool), Some(handle)) = (self.pool.as_mut(), thread_id.strip_prefix("direct:"))
        {
            pool.set_pid(handle, pid);
        }
    }

    /// Store a CLI session ID emitted during a turn, keyed by `(thread_id, bot_handle)`, and
    /// persist it in SQLite. An empty ID clears the saved session.
    pub fn record_cli_session_id_for_turn(
        &mut self,
        turn_id: u64,
        thread_id: &str,
        session_id: String,
    ) {
        let bot_handle = self
            .thread_runs
            .get(&turn_id)
            .map(|r| r.bot_handle.clone())
            .filter(|h| !h.is_empty())
            .or_else(|| {
                thread_id
                    .strip_prefix("direct:")
                    .or_else(|| thread_id.strip_prefix("dm:"))
                    .map(str::to_string)
            })
            .unwrap_or_default();
        if bot_handle.is_empty() {
            return;
        }
        self.record_cli_session_id(thread_id, &bot_handle, session_id);
    }

    /// Whether a native Rust HTTP provider is configured (env key, connected keychain provider,
    /// or local Ollama binary/host).
    pub fn native_provider_configured(&self, provider: &str) -> bool {
        let env_set = |key: &str| {
            std::env::var(key)
                .map(|v| !v.trim().is_empty())
                .unwrap_or(false)
        };
        let keychain_has = |p: &str| self.native_keychain_providers.contains(p);
        match provider {
            "anthropic" => env_set("ANTHROPIC_API_KEY") || keychain_has("anthropic"),
            "openai" => env_set("OPENAI_API_KEY") || keychain_has("openai"),
            "gemini" => {
                env_set("GEMINI_API_KEY")
                    || env_set("GOOGLE_API_KEY")
                    || self
                        .connected_cloud_providers
                        .contains(&CloudProviderId::GoogleAiStudio)
            }
            "openrouter" => {
                env_set("OPENROUTER_API_KEY")
                    || self
                        .connected_cloud_providers
                        .contains(&CloudProviderId::OpenRouter)
            }
            "ollama" => env_set("OLLAMA_HOST") || quel_core::find_in_path("ollama").is_some(),
            _ => false,
        }
    }

    /// Route non-coding `opencode` bots to a native Rust HTTP provider when one is configured.
    fn route_non_coding_native(
        &self,
        bot: Option<&Bot>,
        runtime: String,
        model: String,
    ) -> (String, String) {
        match quel_core::resolve_non_coding_native_route_with(bot, &runtime, &model, |p| {
            self.native_provider_configured(p)
        }) {
            Some(route) => route,
            None => (runtime, model),
        }
    }

    pub fn record_cli_session_id(&mut self, thread_id: &str, bot_handle: &str, session_id: String) {
        let trimmed = session_id.trim().to_string();
        let key = (thread_id.to_string(), bot_handle.to_string());
        if trimmed.is_empty() {
            self.cli_session_ids.remove(&key);
            if let Some(store) = &self.store {
                let _ = store.clear_cli_session_id(thread_id, bot_handle);
            }
        } else {
            self.cli_session_ids.insert(key, trimmed.clone());
            if let Some(store) = &self.store {
                let _ = store.save_cli_session_id(thread_id, bot_handle, &trimmed);
            }
        }
    }

    pub fn pool_next_deadline(&self) -> Option<std::time::Instant> {
        self.pool.as_ref().and_then(|p| p.next_deadline())
    }

    /// Run the idle sweep; returns handles that just went Cold plus the host caps for the reclaim hook.
    pub fn sweep_pool(&mut self) -> Option<(Vec<String>, quel_mux::CgroupCaps)> {
        let pool = self.pool.as_mut()?;
        let cold = pool.sweep(std::time::Instant::now());
        let caps = pool.caps().clone();
        pool.apply_to_bots(&mut self.state.bots);
        Some((cold, caps))
    }

    pub fn active_turn_count(&self) -> usize {
        self.thread_runs.len()
    }

    pub fn is_busy(&self) -> bool {
        !self.thread_runs.is_empty()
    }

    pub fn has_running_turn_in_thread(&self, thread_id: &str) -> bool {
        self.thread_runs.values().any(|r| r.thread_id == thread_id)
    }

    pub fn latest_run_for_thread(&self, thread_id: &str) -> Option<&ThreadRunState> {
        self.thread_runs
            .values()
            .filter(|r| r.thread_id == thread_id)
            .max_by_key(|r| (r.started_at, r.turn_id))
    }

    pub fn run_for_thread_message(
        &self,
        thread_id: &str,
        msg_idx: usize,
        total_msgs: usize,
    ) -> Option<&ThreadRunState> {
        if let Some(run) = self
            .thread_runs
            .values()
            .find(|r| r.thread_id == thread_id && r.placeholder_idx == Some(msg_idx))
        {
            return Some(run);
        }
        if msg_idx + 1 == total_msgs {
            return self
                .thread_runs
                .values()
                .filter(|r| r.thread_id == thread_id && r.placeholder_idx.is_none())
                .max_by_key(|r| (r.started_at, r.turn_id));
        }
        None
    }

    pub(crate) fn latest_turn_id_for_thread(&self, thread_id: &str) -> Option<u64> {
        self.thread_runs
            .iter()
            .filter(|(_, r)| r.thread_id == thread_id)
            .max_by_key(|(id, r)| (r.started_at, **id))
            .map(|(id, _)| *id)
    }

    pub fn is_bot_working(&self, handle: &str) -> bool {
        let direct_tid = format!("direct:{handle}");
        self.thread_runs
            .values()
            .any(|r| r.bot_handle == handle || r.thread_id == direct_tid)
    }

    /// Single-source read accessor for DirectChat messages (prefers `thread_messages_cache`,
    /// falling back to `state.direct_messages` only if populated directly in unit tests).
    pub fn direct_messages_for_thread(&self, thread_id: &str) -> &[ChatMessage] {
        if let Some(cached) = self.thread_messages_cache.get(thread_id) {
            cached.as_slice()
        } else {
            &self.state.direct_messages
        }
    }

    /// Return cached lightweight `ProjectScanSummary` for `dir` (never opens `.codeatlas/context.db`).
    pub fn cached_project_scan(&mut self, dir: &std::path::Path) -> quel_core::ProjectScanSummary {
        if let Some(cached) = self.project_scan_cache.get(dir) {
            return cached.clone();
        }
        let summary = quel_core::scan_project_readonly_light(&dir.to_string_lossy());
        self.project_scan_cache
            .insert(dir.to_path_buf(), summary.clone());
        summary
    }

    pub fn is_bot_unread(&self, handle: &str) -> bool {
        let direct = format!("direct:{handle}");
        let active = self.active_thread_key_for_bot(handle);
        self.unread_threads.contains(&direct) || self.unread_threads.contains(&active)
    }

    pub fn active_run_summary(&self) -> (String, f32) {
        let current_tid = match &self.state.screen {
            Screen::DirectChat { bot_handle } => Some(self.active_thread_key_for_bot(bot_handle)),
            Screen::TeamChat => Some("team".to_string()),
            _ => None,
        };
        if let Some(tid) = current_tid
            && let Some(run) = self.latest_run_for_thread(&tid)
        {
            let count = self.active_turn_count();
            let label = if count > 1 {
                format!("{} (+{} more)", run.runtime_label, count - 1)
            } else {
                run.runtime_label.clone()
            };
            return (label, run.started_at.elapsed().as_secs_f32());
        }
        if let Some(run) = self.thread_runs.values().next() {
            let count = self.active_turn_count();
            let label = if count > 1 {
                format!("{} (+{} more)", run.runtime_label, count - 1)
            } else {
                run.runtime_label.clone()
            };
            return (label, run.started_at.elapsed().as_secs_f32());
        }
        ("agent".into(), 0.0)
    }

    /// Load `active_provider`, `active_model`, and `active_effort` from the given `Bot`
    /// and record `last_active_bot` in `kv_settings`.
    pub fn sync_active_brain_from_bot(&mut self, handle: &str) {
        self.active_bot = Some(handle.to_string());
        if let Some(bot) = self.state.bots.iter().find(|b| b.handle == handle) {
            let prov = if !bot.provider.trim().is_empty() {
                bot.provider.clone()
            } else {
                bot.runtime.clone()
            };
            let mdl = if !bot.model.trim().is_empty() {
                bot.model.clone()
            } else {
                default_model_for_provider(&prov).to_string()
            };
            let eff = if !bot.effort.trim().is_empty() {
                bot.effort.clone()
            } else {
                "high".to_string()
            };
            self.active_provider = prov;
            self.active_model = mdl;
            self.active_effort = eff;
        }
        if let Some(store) = &self.store {
            let _ = store.set_setting("last_active_bot", handle);
            let _ = store.set_setting("last_provider", &self.active_provider);
            let _ = store.set_setting("last_model", &self.active_model);
            let _ = store.set_setting("last_effort", &self.active_effort);
        }
    }

    /// Persist current `active_provider`, `active_model`, and `active_effort` onto the active `Bot`
    /// in memory and SQLite, plus `kv_settings`.
    pub fn persist_active_brain_to_bot(&mut self) {
        let active_handle = self.resolved_active_bot();
        if let Some(handle) = active_handle {
            let mut updated_bot: Option<Bot> = None;
            if let Some(bot) = self.state.bots.iter_mut().find(|b| b.handle == handle) {
                bot.provider = self.active_provider.clone();
                bot.runtime = self.active_provider.clone();
                bot.model = self.active_model.clone();
                bot.effort = self.active_effort.clone();
                updated_bot = Some(bot.clone());
            }
            if let Some(store) = &self.store {
                if let Some(bot) = &updated_bot {
                    let yaml = WardenPolicySpec::for_bot(Vec::new(), bot).to_yaml();
                    let _ = store.save_bot(bot, &yaml);
                }
                let _ = store.set_setting("last_active_bot", &handle);
            }
        }
        if let Some(store) = &self.store {
            let _ = store.set_setting("last_provider", &self.active_provider);
            let _ = store.set_setting("last_model", &self.active_model);
            let _ = store.set_setting("last_effort", &self.active_effort);
        }
    }

    /// Open a bot's direct chat: sync brain, clear unread dot, load messages, and focus composer.
    pub fn open_direct_chat(&mut self, handle: &str) {
        self.sync_active_brain_from_bot(handle);
        self.unread_threads.remove(&format!("direct:{handle}"));
        self.load_direct_history(handle);
        self.state.screen = Screen::DirectChat {
            bot_handle: handle.to_string(),
        };
        self.active_modal = None;
        self.focus = FocusPane::Composer;
        self.auto_follow = true;
        self.main_scroll = 0;
    }

    /// Screen that currently receives key routing (modal overlay wins over the chat canvas).
    pub fn active_screen(&self) -> Screen {
        self.active_modal
            .clone()
            .unwrap_or_else(|| self.state.screen.clone())
    }

    /// Open a utility screen as a floating modal over the chat canvas.
    pub fn open_modal(&mut self, screen: Screen) {
        self.active_modal = Some(screen);
        self.focus = FocusPane::Main;
        self.list_cursor = 0;
        self.slash_popup_open = false;
        self.slash_explicitly_selected = false;
    }

    /// Close the active modal and return focus to the composer without touching chat state.
    pub fn close_modal(&mut self) {
        self.active_modal = None;
        self.focus = FocusPane::Composer;
    }

    pub fn command_palette_items(&self) -> Vec<CommandPaletteItem> {
        let mut items = Vec::new();
        for (screen, label, hint) in [
            (Screen::Skills, "Skills", "/skills"),
            (Screen::Plugins, "Plugins", "/plugins"),
            (Screen::Providers, "Providers", "/providers"),
            (Screen::Settings, "Settings", "/settings"),
            (Screen::DevStudio, "Dev Studio", "/dev-studio"),
            (Screen::Vault, "Vault", "/vault"),
            (Screen::Workflows, "Workflows", "/workflows"),
            (Screen::Connect, "Connect", "/connect"),
            (Screen::Board, "Board", "/board"),
            (Screen::Lessons, "Lessons", "/lessons"),
        ] {
            items.push(CommandPaletteItem {
                label: format!("Open {label}"),
                hint: hint.to_string(),
                action: CommandPaletteAction::OpenModal(screen),
            });
        }
        for bot in &self.state.bots {
            items.push(CommandPaletteItem {
                label: format!("Switch to {}", bot.handle),
                hint: "bot".into(),
                action: CommandPaletteAction::SwitchBot(bot.handle.clone()),
            });
        }
        items.push(CommandPaletteItem {
            label: "Toggle sidebar".into(),
            hint: "Ctrl+B".into(),
            action: CommandPaletteAction::ToggleSidebar,
        });
        items.push(CommandPaletteItem {
            label: "Toggle permission mode".into(),
            hint: "Shift+Tab".into(),
            action: CommandPaletteAction::TogglePermissionMode,
        });
        items.push(CommandPaletteItem {
            label: "New thread".into(),
            hint: "/thread new".into(),
            action: CommandPaletteAction::NewThread,
        });
        items
    }

    pub fn filtered_command_palette_items(&self) -> Vec<CommandPaletteItem> {
        let query = self.command_palette_query.trim().to_lowercase();
        self.command_palette_items()
            .into_iter()
            .filter(|item| {
                query.is_empty()
                    || fuzzy_subsequence(&query, &item.label.to_lowercase())
                    || fuzzy_subsequence(&query, &item.hint.to_lowercase())
            })
            .collect()
    }

    pub fn execute_command_palette_action(&mut self, action: CommandPaletteAction) {
        match action {
            CommandPaletteAction::OpenModal(screen) => self.open_modal(screen),
            CommandPaletteAction::SwitchBot(handle) => {
                self.open_direct_chat(&handle);
                self.state.status_toast = Some(format!("Chatting with {handle}"));
            }
            CommandPaletteAction::ToggleSidebar => {
                self.sidebar_open = !self.sidebar_open;
                if !self.sidebar_open && self.focus == FocusPane::Sidebar {
                    self.focus = FocusPane::Composer;
                }
            }
            CommandPaletteAction::TogglePermissionMode => {
                let next = self.permission_mode.next();
                self.set_permission_mode(next);
                self.state.status_toast = Some(format!(
                    "Permission mode -> {}",
                    self.permission_mode.badge_label()
                ));
            }
            CommandPaletteAction::NewThread => self.create_workspace_thread(None),
        }
    }

    /// Thread id of the chat currently focused in the main pane.
    pub fn focused_thread_id(&self) -> Option<String> {
        match &self.state.screen {
            Screen::DirectChat { bot_handle } => Some(self.active_thread_key_for_bot(bot_handle)),
            Screen::TeamChat => Some("team".to_string()),
            _ => None,
        }
    }

    pub fn active_workspace_thread(&self) -> Option<(usize, &WorkspaceThread)> {
        self.workspace_threads
            .get(self.active_thread_idx)
            .map(|t| (self.active_thread_idx + 1, t))
    }

    pub fn active_thread_key_for_bot(&self, bot_handle: &str) -> String {
        if self.active_thread_idx > 0
            && let Some(t) = self.workspace_threads.get(self.active_thread_idx)
        {
            return t.id.clone();
        }
        format!("direct:{bot_handle}")
    }

    pub fn create_workspace_thread(&mut self, title: Option<&str>) {
        let proj_path = self.active_project_dir().to_string_lossy().into_owned();
        let default_bot = self
            .resolved_active_bot()
            .unwrap_or_else(|| "@builder".to_string());
        let created = if let Some(store) = &self.store {
            store
                .create_workspace_thread(&proj_path, &default_bot, title)
                .ok()
        } else {
            None
        }
        .unwrap_or_else(|| {
            let n = self.workspace_threads.len() + 1;
            let clean = title
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("Thread #{n}"));
            WorkspaceThread {
                id: format!("thread:demo-{n}"),
                project_path: proj_path,
                default_bot_handle: default_bot.clone(),
                title: clean,
                created_at: 0,
                updated_at: 0,
            }
        });
        let label = created.title.clone();
        self.workspace_threads.push(created);
        let new_idx = self.workspace_threads.len() - 1;
        self.switch_workspace_thread_by_index(new_idx);
        self.state.status_toast = Some(format!(
            "Created & switched to thread #{} ({label})",
            new_idx + 1
        ));
    }

    pub fn switch_workspace_thread_by_index(&mut self, idx: usize) {
        if idx >= self.workspace_threads.len() {
            return;
        }
        self.active_modal = None;
        self.active_thread_idx = idx;
        self.thread_switcher_cursor = idx;
        self.main_scroll = 0;
        self.auto_follow = true;
        self.pending_action_approval = None;

        let bot_handle = self
            .resolved_active_bot()
            .unwrap_or_else(|| "@builder".to_string());
        if !matches!(self.state.screen, Screen::DirectChat { .. }) {
            self.state.screen = Screen::DirectChat {
                bot_handle: bot_handle.clone(),
            };
        }
        self.load_direct_history(&bot_handle);
        if let Some((num, t)) = self.active_workspace_thread() {
            self.state.status_toast = Some(format!("Switched to thread #{num} · {}", t.title));
        }
    }

    pub fn switch_workspace_thread(&mut self, target: &str) {
        let trimmed = target.trim();
        if let Ok(n) = trimmed.parse::<usize>()
            && n >= 1
            && n <= self.workspace_threads.len()
        {
            self.switch_workspace_thread_by_index(n - 1);
            return;
        }
        let lower = trimmed.to_lowercase();
        if let Some(idx) = self
            .workspace_threads
            .iter()
            .position(|t| t.id == trimmed || t.title.to_lowercase().contains(&lower))
        {
            self.switch_workspace_thread_by_index(idx);
        } else {
            self.state.status_toast = Some(format!("Thread not found: {trimmed}"));
        }
    }

    pub fn rename_active_workspace_thread(&mut self, new_title: &str) {
        let clean = new_title.trim();
        if clean.is_empty() {
            self.state.status_toast = Some("Usage: /thread rename <title>".into());
            return;
        }
        if let Some(t) = self.workspace_threads.get_mut(self.active_thread_idx) {
            t.title = clean.to_string();
            let tid = t.id.clone();
            if let Some(store) = &self.store {
                let _ = store.rename_workspace_thread(&tid, clean);
            }
            self.state.status_toast = Some(format!(
                "Renamed thread #{} -> {clean}",
                self.active_thread_idx + 1
            ));
        }
    }

    pub fn set_timed_toast(&mut self, msg: impl Into<String>, dur: std::time::Duration) {
        self.state.status_toast = Some(msg.into());
        self.toast_expires_at = Some(std::time::Instant::now() + dur);
    }

    pub fn expire_toast_if_needed(&mut self) -> bool {
        if let Some(deadline) = self.toast_expires_at
            && std::time::Instant::now() >= deadline
        {
            self.toast_expires_at = None;
            self.state.status_toast = None;
            return true;
        }
        false
    }

    pub fn advance_spinner(&mut self) {
        if !self.is_busy() {
            return;
        }
        self.spinner_tick = self.spinner_tick.wrapping_add(1);
        for run in self.thread_runs.values_mut() {
            run.spinner_tick = run.spinner_tick.wrapping_add(1);
        }
    }

    pub fn rotate_tip(&mut self) {
        self.tip_index = (self.tip_index + 1) % FOOTER_TIPS.len();
    }

    pub fn current_footer_tip(&self) -> &'static str {
        FOOTER_TIPS[self.tip_index % FOOTER_TIPS.len()]
    }

    pub fn spinner_glyph(&self) -> &'static str {
        const FRAMES: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
        FRAMES[self.spinner_tick % FRAMES.len()]
    }

    pub fn delete_bot_by_handle(&mut self, raw_handle: &str) {
        let handle = if raw_handle.starts_with('@') {
            raw_handle.to_string()
        } else {
            format!("@{raw_handle}")
        };
        let before = self.state.bots.len();
        self.state.bots.retain(|b| b.handle != handle);
        if let Some(store) = &self.store {
            let _ = store.delete_bot(&handle);
        }
        if let Some(proj) = self.state.projects.get_mut(self.active_project_idx) {
            proj.active_bots = self.state.bots.len();
        }
        if self.state.bots.len() < before {
            // Cancel any running turns for this bot and clean up caches/unread badges/active_bot.
            let direct_tid = format!("direct:{handle}");
            if self.has_running_turn_in_thread(&direct_tid) {
                self.cancel_thread_turn(&direct_tid);
            }
            let bot_turn_tids: Vec<String> = self
                .thread_runs
                .values()
                .filter(|r| r.bot_handle == handle)
                .map(|r| r.thread_id.clone())
                .collect();
            for tid in bot_turn_tids {
                self.cancel_thread_turn(&tid);
            }
            self.thread_messages_cache.remove(&direct_tid);
            self.thread_artifacts_cache.remove(&direct_tid);
            self.unread_threads.remove(&direct_tid);
            self.sequential_bot_queue
                .retain(|(_, bot, _)| bot != &handle);
            if self.active_bot.as_deref() == Some(handle.as_str()) {
                self.active_bot = self.state.bots.first().map(|b| b.handle.clone());
            }
            if matches!(&self.state.screen, Screen::DirectChat { bot_handle } if bot_handle == &handle)
            {
                self.state.direct_messages.clear();
                self.state.screen = Screen::Entry;
            }
            if self.store.is_some() && self.state.bots.is_empty() {
                self.first_run_setup = true;
            }
            self.state.status_toast = Some(format!("Deleted bot {handle} from quel.db"));
        } else {
            self.state.status_toast = Some(format!("Bot {handle} not found"));
        }
    }

    pub fn preferred_detected_runtime(&self) -> String {
        self.state
            .runtimes
            .iter()
            .find(|r| r.detected)
            .map(|r| r.name.clone())
            .unwrap_or_else(|| "ollama/native".into())
    }

    pub fn composer_text(&self) -> String {
        self.composer_lines.join("\n")
    }

    pub fn clear_composer(&mut self) {
        self.composer_lines = vec![String::new()];
        self.composer_row = 0;
        self.composer_attachments.clear();
        self.slash_popup_open = false;
        self.slash_selected = 0;
        self.slash_explicitly_selected = false;
    }

    pub fn attach_composer_image(&mut self, path: std::path::PathBuf) -> String {
        self.attachment_seq += 1;
        let label = format!("paste-{}.png", self.attachment_seq);
        self.composer_attachments.push(ComposerAttachment {
            label: label.clone(),
            path,
        });
        label
    }

    pub fn remove_composer_attachment(&mut self, idx: usize) -> Option<ComposerAttachment> {
        if idx < self.composer_attachments.len() {
            Some(self.composer_attachments.remove(idx))
        } else {
            None
        }
    }

    pub fn set_permission_mode(&mut self, mode: PermissionMode) {
        self.permission_mode = mode;
        if let Some(store) = &self.store {
            let _ = store.set_setting("permission_mode", mode.label());
        }
    }

    pub fn set_studio_image_provider(&mut self, provider: ImageGenProvider) {
        self.studio_image_provider = provider;
        if let Some(store) = &self.store {
            let _ = store.set_setting("studio_image_provider", provider.key());
        }
    }

    pub fn set_studio_video_provider(&mut self, provider: VideoGenProvider) {
        self.studio_video_provider = provider;
        if let Some(store) = &self.store {
            let _ = store.set_setting("studio_video_provider", provider.key());
        }
    }

    pub fn watch_dirs(&self) -> Vec<std::path::PathBuf> {
        let mut dirs_vec = Vec::new();
        if let Some(home) = std::env::var_os("HOME") {
            dirs_vec.push(std::path::PathBuf::from(home).join("Downloads"));
        }
        dirs_vec.push(self.active_project_dir().join(".quel/inbox"));
        dirs_vec
    }

    pub fn set_watch_downloads(&mut self, enabled: bool) {
        self.watch_downloads_enabled = enabled;
        let dirs = self.watch_dirs();
        let attach_dir = self.active_project_dir().join(".quel/attachments");
        if enabled {
            self.state.status_toast =
                Some("Downloads watcher ON (monitoring ~/Downloads & .quel/inbox)".into());
        } else {
            self.state.status_toast = Some("Downloads watcher OFF".into());
        }
        if let Some(tx) = &self.dispatch_tx {
            let _ = tx.send(BackendDispatch::SetWatchDownloads {
                enabled,
                dirs,
                attach_dir,
            });
        }
    }

    pub fn notify_watched_download_image(&mut self, path: std::path::PathBuf) {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("image.png");
        self.last_watched_image = Some(path.clone());
        self.state.status_toast = Some(format!(
            "New image in Downloads: {name} — press Ctrl+I to attach"
        ));
    }

    pub fn is_action_auto_allowed(&self, kind: &PendingActionKind) -> bool {
        self.session_allowlist
            .is_allowed(self.permission_mode, kind)
    }

    /// Request per-action approval inline in the chat stream if not auto-allowed by the active
    /// `PermissionMode` or `SessionAllowlist`. Returns `true` if immediately allowed.
    pub fn request_action_approval(
        &mut self,
        thread_id: String,
        bot_handle: String,
        kind: PendingActionKind,
    ) -> bool {
        if self.is_action_auto_allowed(&kind) {
            return true;
        }
        self.pending_action_approval = Some(PendingActionApproval {
            thread_id,
            bot_handle,
            kind,
            selected: 0,
        });
        self.auto_follow = true;
        self.emit_osc(Osc7501State::NeedsApproval { count: 1 });
        false
    }

    /// Capture an interactive question emitted by a headless CLI (`opencode` `question`,
    /// `claude` `AskUserQuestion`) so it renders as a clickable/quick-key card in the chat stream.
    pub fn record_turn_ask_card(&mut self, turn_id: u64, thread_id: &str, card: AskQuestionCard) {
        if let Some(run) = self.thread_runs.get_mut(&turn_id) {
            run.captured_ask_card = Some(card);
        } else if let Some(fallback_id) = self.latest_turn_id_for_thread(thread_id)
            && let Some(run) = self.thread_runs.get_mut(&fallback_id)
        {
            run.captured_ask_card = Some(card);
        }
    }

    /// Record a Warden egress-blocked event from a turn and present the inline `1 / 2 / 3` card
    /// in the owning chat thread.
    pub fn record_warden_egress_blocked(&mut self, turn_id: u64, thread_id: &str, host: String) {
        let host = host.trim().to_string();
        if host.is_empty() {
            return;
        }
        let run_opt = self.thread_runs.get(&turn_id).or_else(|| {
            self.latest_turn_id_for_thread(thread_id)
                .and_then(|id| self.thread_runs.get(&id))
        });
        let (bot_handle, runtime, project_key, retry_request) = if let Some(run) = run_opt {
            let rt = run
                .retry_request
                .as_ref()
                .map(|(r, _)| r.runtime.clone())
                .unwrap_or_else(|| self.active_provider.clone());
            let proj = run
                .retry_request
                .as_ref()
                .map(|(r, _)| r.cwd.to_string_lossy().into_owned())
                .unwrap_or_else(|| self.active_project_dir().to_string_lossy().into_owned());
            (run.bot_handle.clone(), rt, proj, run.retry_request.clone())
        } else {
            let handle = self.active_bot.clone().unwrap_or_else(|| {
                thread_id
                    .strip_prefix("direct:")
                    .unwrap_or("@bot")
                    .to_string()
            });
            (
                handle,
                self.active_provider.clone(),
                self.active_project_dir().to_string_lossy().into_owned(),
                None,
            )
        };
        let card = PendingActionApproval {
            thread_id: thread_id.to_string(),
            bot_handle,
            kind: PendingActionKind::WardenEgressBlocked {
                host: host.clone(),
                runtime,
                project_key,
                retry_request,
            },
            selected: 0,
        };
        if let Some(existing) = &self.pending_action_approval {
            let already_active = matches!(
                &existing.kind,
                PendingActionKind::WardenEgressBlocked { host: h, .. }
                    if existing.thread_id == thread_id && h == &host
            );
            let already_queued = self.pending_egress_queue.iter().any(|c| {
                c.thread_id == thread_id
                    && matches!(
                        &c.kind,
                        PendingActionKind::WardenEgressBlocked { host: h, .. } if h == &host
                    )
            });
            if !already_active && !already_queued {
                self.pending_egress_queue.push_back(card);
            }
            let total = 1 + self.pending_egress_queue.len();
            self.emit_osc(Osc7501State::NeedsApproval { count: total });
            self.state.status_toast = Some(format!(
                "Warden blocked `{host}` (+{} queued) — ↑/↓ + Enter or 1/2/3 (Esc to keep blocked)",
                self.pending_egress_queue.len()
            ));
            return;
        }
        self.pending_action_approval = Some(card);
        self.auto_follow = true;
        self.emit_osc(Osc7501State::NeedsApproval { count: 1 });
        self.state.status_toast = Some(format!(
            "Warden blocked `{host}` — ↑/↓ + Enter or 1/2/3 (Esc to keep blocked)"
        ));
    }

    /// Resolve an inline per-action approval card using quick keys `1`, `2`, `3`.
    pub fn resolve_inline_action_approval(&mut self, choice: u8) {
        let Some(card) = self.pending_action_approval.take() else {
            return;
        };
        if let PendingActionKind::WardenEgressBlocked {
            host,
            runtime,
            project_key,
            retry_request,
        } = card.kind
        {
            match choice {
                1 => {
                    if self.has_running_turn_in_thread(&card.thread_id) {
                        self.cancel_thread_turn(&card.thread_id);
                    }
                    if let Some((req, mode)) = retry_request {
                        self.append_retry_placeholder(&req.thread_id, &req.bot_handle);
                        self.dispatch_prepared_turn_with_extra_hosts(
                            *req,
                            mode,
                            std::slice::from_ref(&host),
                        );
                        self.state.status_toast =
                            Some(format!("Allowed `{host}` once — retrying turn"));
                    } else {
                        self.emit_osc(Osc7501State::Idle);
                        self.state.status_toast = Some(format!("Allowed `{host}` once"));
                    }
                }
                2 => {
                    if let Some(store) = &self.store {
                        let _ = persist_workspace_warden_allow_host(
                            store,
                            &project_key,
                            &runtime,
                            &host,
                        );
                    }
                    let rt_key = canonical_provider_key(&runtime);
                    let entry = self
                        .workspace_warden_allow_hosts
                        .entry((project_key.clone(), rt_key))
                        .or_default();
                    if !entry.iter().any(|h| h == &host) {
                        entry.push(host.clone());
                    }
                    if self.has_running_turn_in_thread(&card.thread_id) {
                        self.cancel_thread_turn(&card.thread_id);
                    }
                    if let Some((req, mode)) = retry_request {
                        self.append_retry_placeholder(&req.thread_id, &req.bot_handle);
                        self.dispatch_prepared_turn_with_extra_hosts(
                            *req,
                            mode,
                            std::slice::from_ref(&host),
                        );
                        self.state.status_toast = Some(format!(
                            "Allowed `{host}` for `{runtime}` in this workspace — retrying turn"
                        ));
                    } else {
                        self.emit_osc(Osc7501State::Idle);
                        self.state.status_toast =
                            Some(format!("Saved `{host}` for `{runtime}` in this workspace"));
                    }
                }
                _ => {
                    if !self.is_busy() {
                        self.emit_osc(Osc7501State::Idle);
                    }
                    self.state.status_toast = Some(format!("Kept `{host}` blocked by Warden"));
                }
            }
            if self.pending_action_approval.is_none() {
                self.pending_action_approval = self.pending_egress_queue.pop_front();
            }
            return;
        }
        if let PendingActionKind::CreatePrivilegedBot {
            mut bot,
            warden_yaml,
            access_tag,
        } = card.kind
        {
            match choice {
                1 => {
                    if let Some(store) = &self.store {
                        let _ = store.save_bot(&bot, &warden_yaml);
                    }
                    let handle = bot.handle.clone();
                    self.state.bots.push(*bot);
                    self.first_run_setup = false;
                    if let Some(proj) = self.state.projects.get_mut(self.active_project_idx) {
                        proj.active_bots = self.state.bots.len();
                    }
                    self.emit_osc(Osc7501State::Idle);
                    self.state.status_toast =
                        Some(format!("Approved & created {handle} ({access_tag})"));
                }
                2 => {
                    bot.powers.edit_worktree = false;
                    bot.powers.run_shell = false;
                    let ro_yaml = WardenPolicySpec::for_bot(Vec::new(), &bot).to_yaml();
                    if let Some(store) = &self.store {
                        let _ = store.save_bot(&bot, &ro_yaml);
                    }
                    let handle = bot.handle.clone();
                    self.state.bots.push(*bot);
                    self.first_run_setup = false;
                    if let Some(proj) = self.state.projects.get_mut(self.active_project_idx) {
                        proj.active_bots = self.state.bots.len();
                    }
                    self.emit_osc(Osc7501State::Idle);
                    self.state.status_toast =
                        Some(format!("Created {handle} as read-only (downgraded)"));
                }
                _ => {
                    self.emit_osc(Osc7501State::Idle);
                    self.state.status_toast =
                        Some(format!("Rejected bot creation for {}", bot.handle));
                }
            }
            return;
        }
        if self.permission_mode == PermissionMode::Plan {
            match choice {
                1 => {
                    self.set_permission_mode(PermissionMode::AutoAcceptEdits);
                    self.emit_osc(Osc7501State::Idle);
                    self.state.status_toast =
                        Some("Switched to Auto-Accept Edits & allowed action".into());
                }
                2 => {
                    self.set_permission_mode(PermissionMode::Manual);
                    self.emit_osc(Osc7501State::Idle);
                    self.state.status_toast = Some("Switched to Manual mode".into());
                }
                _ => {
                    self.emit_osc(Osc7501State::Idle);
                    self.focus = FocusPane::Composer;
                    self.state.status_toast =
                        Some("Kept Plan mode — tell the agent what to do instead".into());
                }
            }
            return;
        }

        match choice {
            1 => {
                self.emit_osc(Osc7501State::Idle);
                self.state.status_toast = Some("Allowed action once".into());
            }
            2 => {
                match &card.kind {
                    PendingActionKind::FileEdit { .. } => {
                        self.session_allowlist.allow_edits = true;
                        self.state.status_toast =
                            Some("Unlocked file edits for this session".into());
                    }
                    PendingActionKind::ShellCommand { command } => {
                        if let Some(prefix) = self.session_allowlist.allow_command_prefix(command) {
                            self.state.status_toast =
                                Some(format!("Allowlisted `{prefix}*` for this session"));
                        } else {
                            self.state.status_toast = Some(
                                "Allowed once (destructive/chained commands are not wildcard-allowlisted)".into(),
                            );
                        }
                    }
                    PendingActionKind::CreatePrivilegedBot { .. }
                    | PendingActionKind::WardenEgressBlocked { .. } => {}
                }
                self.emit_osc(Osc7501State::Idle);
            }
            _ => {
                if self.has_running_turn_in_thread(&card.thread_id) {
                    self.cancel_thread_turn(&card.thread_id);
                }
                self.emit_osc(Osc7501State::Idle);
                self.focus = FocusPane::Composer;
                self.state.status_toast =
                    Some("Action cancelled — tell the agent what to do instead".into());
            }
        }
    }

    pub fn pending_approvals(&self) -> usize {
        self.state
            .approvals
            .iter()
            .filter(|a| a.status == ApprovalStatus::Pending)
            .count()
    }

    pub fn emit_osc(&mut self, osc: Osc7501State) {
        let seq = osc.to_escape_sequence();
        // Record printable summary in OSC log
        let summary = seq
            .trim_start_matches("\x1b]7501;")
            .trim_end_matches('\x07')
            .to_string();
        self.state.osc_log.push(format!("OSC 7501: {summary}"));
        if self.state.osc_log.len() > 20 {
            self.state.osc_log.remove(0);
        }
        self.pending_osc_7501 = Some(osc);
    }

    pub fn resolved_active_bot(&self) -> Option<String> {
        if let Screen::DirectChat { bot_handle } = &self.state.screen {
            return Some(bot_handle.clone());
        }
        self.active_bot
            .clone()
            .or_else(|| self.state.bots.first().map(|b| b.handle.clone()))
    }

    pub fn sidebar_nodes(&self) -> Vec<SidebarNode> {
        let mut nodes = Vec::new();

        // Projects
        nodes.push(SidebarNode::Section {
            id: "projects",
            label: "PROJECTS",
        });
        if !self.collapsed_sections.contains(&"projects") {
            for p in &self.state.projects {
                nodes.push(SidebarNode::Project {
                    name: p.name.clone(),
                });
            }
        }

        // Bots (clean flat list grouped by live pool)
        nodes.push(SidebarNode::Section {
            id: "bots",
            label: "BOTS",
        });
        if !self.collapsed_sections.contains(&"bots") {
            for pool in [
                PoolState::Hot,
                PoolState::Warm,
                PoolState::Cold,
                PoolState::Tier1,
            ] {
                for b in self.state.bots.iter().filter(|b| b.pool == pool) {
                    nodes.push(SidebarNode::Bot {
                        handle: b.handle.clone(),
                        pool,
                    });
                }
            }
        }

        if !self.pty_manager.is_empty() {
            nodes.push(SidebarNode::Section {
                id: "playgrounds",
                label: "PLAYGROUNDS",
            });
            if !self.collapsed_sections.contains(&"playgrounds") {
                for sess in self.pty_manager.ordered_sessions() {
                    nodes.push(SidebarNode::Playground {
                        session_id: sess.id.clone(),
                        title: sess.title.clone(),
                        alive: sess.is_alive(),
                        unread: sess.is_unread(),
                    });
                }
            }
        }
        nodes
    }

    /// Spawn a concurrent background PTY playground and switch focus into it without blocking Quel.
    pub fn spawn_playground(
        &mut self,
        title: impl Into<String>,
        bin: &str,
        args: Vec<String>,
    ) -> Option<String> {
        let title_str = title.into();
        let cwd = self.active_project_dir();
        let rect = self.main_rect.get();
        let rows = rect.map_or(24, |r| r.height.saturating_sub(2).max(8));
        let cols = rect.map_or(100, |r| r.width.saturating_sub(2).max(40));
        // Resolve bare commands away from stale mise shims so `/pty freebuff` and `/pty claude`
        // start the real installed CLI even when a shim precedes it on PATH.
        let resolved_bin = if bin.contains('/') {
            bin.to_string()
        } else {
            quel_core::find_in_path(bin)
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|| bin.to_string())
        };
        match self.pty_manager.spawn_session(
            title_str.clone(),
            &resolved_bin,
            &args,
            Some(&cwd),
            rows,
            cols,
        ) {
            Ok(session_id) => {
                self.state.screen = Screen::Playground {
                    session_id: session_id.clone(),
                };
                self.focus = FocusPane::Main;
                self.pty_manager.set_focused(Some(&session_id));
                self.state.status_toast = Some(format!(
                    "Playground `{title_str}` running · Ctrl+G / F2 to detach · Ctrl+Shift+W to close"
                ));
                Some(session_id)
            }
            Err(e) => {
                self.state.status_toast = Some(format!("Failed to start `{bin}` playground: {e}"));
                None
            }
        }
    }

    pub fn focus_playground(&mut self, session_id: &str) {
        if self.pty_manager.get(session_id).is_some() {
            self.state.screen = Screen::Playground {
                session_id: session_id.to_string(),
            };
            self.focus = FocusPane::Main;
            self.pty_manager.set_focused(Some(session_id));
        }
    }

    pub fn close_playground(&mut self, session_id: &str) {
        let next_id = self
            .pty_manager
            .next_session_id(session_id)
            .filter(|id| id != session_id);
        let closed = self.pty_manager.close_session(session_id);
        if closed {
            if let Some(next) = next_id {
                self.state.screen = Screen::Playground {
                    session_id: next.clone(),
                };
                self.focus = FocusPane::Main;
                self.pty_manager.set_focused(Some(&next));
            } else {
                self.state.screen = Screen::TeamChat;
                self.focus = FocusPane::Composer;
                self.pty_manager.set_focused(None);
            }
            self.state.status_toast = Some(format!("Closed playground `{session_id}`"));
        }
    }

    pub fn active_playground_id(&self) -> Option<&str> {
        match &self.state.screen {
            Screen::Playground { session_id } => Some(session_id.as_str()),
            _ => None,
        }
    }

    pub fn sync_pty_focus(&self) {
        if self.focus == FocusPane::Main {
            self.pty_manager.set_focused(self.active_playground_id());
        } else {
            self.pty_manager.set_focused(None);
        }
    }

    /// Drop the decoded keyframe preview whenever leaving `/dev-studio` so idle RAM stays `<50 MiB`.
    pub fn evict_studio_preview_if_needed(&self) {
        if self.state.screen != Screen::DevStudio {
            *self.studio_preview_cache.borrow_mut() = None;
        }
    }

    /// Lazily load or reuse the single cached 960x540 keyframe for the selected studio asset.
    pub fn ensure_studio_preview_loaded(&self, path: &std::path::Path) {
        let needs_load = self
            .studio_preview_cache
            .borrow()
            .as_ref()
            .is_none_or(|c| c.source_path != path);
        if needs_load {
            *self.studio_preview_cache.borrow_mut() = StudioPreviewCache::load_capped(path);
        }
    }

    pub fn refresh_studio_assets(&mut self) {
        let project_dir = self.active_project_dir();
        if let Some(tx) = self.studio_assets_tx.clone() {
            tokio::task::spawn_blocking(move || {
                let assets = scan_local_media_assets(&project_dir);
                let _ = tx.send(assets);
            });
            return;
        }
        let disk_assets = scan_local_media_assets(&project_dir);
        self.apply_studio_assets(disk_assets);
    }

    pub fn apply_studio_assets(&mut self, disk_assets: Vec<StudioAsset>) {
        if self.store.is_some() || !disk_assets.is_empty() {
            self.state.studio_assets = disk_assets;
            if self.state.selected_studio_asset >= self.state.studio_assets.len() {
                self.state.selected_studio_asset = 0;
            }
        }
    }

    /// Guarantee a newly generated image/video is immediately visible and selected in `/dev-studio`
    /// even if the user switched active projects while generation ran in the background.
    pub fn register_generated_studio_asset(&mut self, path: &str, model: &str, bytes: usize) {
        self.refresh_studio_assets();
        let target = std::path::PathBuf::from(path);
        let target_norm = normalize_path_lexically(&target);
        let existing_idx = self.state.studio_assets.iter().position(|a| {
            a.resolved_path().is_some_and(|p| {
                let pb = std::path::PathBuf::from(p);
                pb == target || normalize_path_lexically(&pb) == target_norm
            })
        });
        if let Some(idx) = existing_idx {
            self.state.selected_studio_asset = idx;
            return;
        }
        let kb = (bytes as f64) / 1024.0;
        let fname = target
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "generated.png".into());
        let ext = target
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("PNG")
            .to_uppercase();
        self.state.studio_assets.insert(
            0,
            StudioAsset {
                id: format!("M-{:02}", self.state.studio_assets.len() + 1),
                title: fname,
                kind: format!("{ext} · {model} ({kb:.1} KiB)"),
                resolution: if matches!(ext.as_str(), "MP4" | "WEBM" | "MOV") {
                    "Video".into()
                } else {
                    "Image".into()
                },
                protocol: format!("Press [o] -> open {path}"),
                preview_art: vec![
                    "┏━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━┓".into(),
                    format!(
                        "┃  [{}] {:<31}┃",
                        ext,
                        model.chars().take(31).collect::<String>()
                    ),
                    format!("┃  Size: {:<8.1} KiB                  ┃", kb),
                    "┗━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━┛".into(),
                ],
                metadata: format!("Saved to {path}"),
                path: Some(target),
            },
        );
        self.state.selected_studio_asset = 0;
        *self.studio_preview_cache.borrow_mut() = None;
    }
}

/// Normalize `.` / `..` components without touching the filesystem, keeping the TUI event loop
/// free of synchronous `canonicalize` calls.
fn normalize_path_lexically(path: &std::path::Path) -> std::path::PathBuf {
    use std::path::Component;
    let mut out = std::path::PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn extract_last_code_block(markdown: &str) -> Option<String> {
    let mut blocks = Vec::new();
    let mut in_fence = false;
    let mut cur = String::new();
    for line in markdown.lines() {
        if line.trim_start().starts_with("```") {
            if in_fence {
                blocks.push(cur.trim_end().to_string());
                cur.clear();
                in_fence = false;
            } else {
                in_fence = true;
            }
        } else if in_fence {
            cur.push_str(line);
            cur.push('\n');
        }
    }
    blocks.pop().filter(|b| !b.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slash_command_navigation_and_wizard_spawn() {
        let mut app = App::new();
        app.execute_slash_command("/create-bot @growth");
        assert!(app.wizard.is_some());
        let w = app.wizard.as_ref().unwrap();
        assert_eq!(w.handle, "@growth");
        assert_eq!(w.role(), BotRole::GrowthBot);

        // Advance through wizard steps and confirm spawn
        let before = app.state.bots.len();
        app.wizard.as_mut().unwrap().step = 7;
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.state.bots.len(), before + 1);
        assert!(app.state.bots.iter().any(|b| b.handle == "@growth"));
    }

    #[test]
    fn approval_updates_pending_count_and_osc_log() {
        let mut app = App::new();
        let initial = app.pending_approvals();
        app.execute_slash_command("/approve");
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        assert_eq!(app.pending_approvals(), initial - 1);
        assert!(app.state.osc_log.last().unwrap().contains("OSC 7501"));
    }

    #[test]
    fn esc_priority_modal_then_hard_cancel_then_focus() {
        let mut app = App::new();
        app.state.screen = Screen::DirectChat {
            bot_handle: "@builder".into(),
        };
        app.state.direct_messages.push(ChatMessage {
            sender: "builder".into(),
            handle: "@builder".into(),
            timestamp: "now".into(),
            body: "Partial streamed reply".into(),
            thinking: None,
            thinking_expanded: false,
            tool_calls: Vec::new(),
            duration_ms: None,
            ask_card: None,
            is_user: false,
        });
        let (turn_id, token) = app.allocate_turn_token();
        app.thread_runs.insert(
            turn_id,
            ThreadRunState::new("claude/sonnet".into(), None, false)
                .with_target("direct:@builder", "@builder", Some(0))
                .bind_turn(turn_id, token.clone()),
        );
        app.help_open = true;
        app.slash_popup_open = true;

        // 1. Modal open -> Esc closes modal, does NOT cancel running turn
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(!app.help_open);
        assert!(!token.is_cancelled());
        assert!(app.is_busy());

        // 2. Inline popup open -> Esc closes popup, does NOT cancel running turn
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(!app.slash_popup_open);
        assert!(!token.is_cancelled());
        assert!(app.is_busy());

        // 3. Running turn -> Esc hard-cancels token, keeps partial text + [cancelled], sets Idle + OSC 7501
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(token.is_cancelled());
        assert!(!app.is_busy());
        let body = &app.state.direct_messages.last().unwrap().body;
        assert!(body.contains("Partial streamed reply"));
        assert!(body.ends_with(CANCELLED_TAG));
        assert_eq!(app.pending_osc_7501, Some(Osc7501State::Idle));

        // 4. Idle in Composer -> Esc returns focus cleanly to Main
        app.focus = FocusPane::Composer;
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.focus, FocusPane::Main);
    }

    #[test]
    fn copy_hotkeys_y_ctrl_y_c_shift_y_and_alt_m() {
        let mut app = App::new();
        app.state.screen = Screen::DirectChat {
            bot_handle: "@builder".into(),
        };
        app.state.direct_messages = vec![
            ChatMessage {
                sender: "You".into(),
                handle: "@you".into(),
                timestamp: "now".into(),
                body: "Show hello world".into(),
                thinking: None,
                thinking_expanded: false,
                tool_calls: Vec::new(),
                duration_ms: None,
                ask_card: None,
                is_user: true,
            },
            ChatMessage {
                sender: "builder".into(),
                handle: "@builder".into(),
                timestamp: "now".into(),
                body: "Here is code:\n```rust\nfn main() {}\n```".into(),
                thinking: None,
                thinking_expanded: false,
                tool_calls: Vec::new(),
                duration_ms: None,
                ask_card: None,
                is_user: false,
            },
        ];

        // `y` in Main copies clean message body + 2s toast
        app.focus = FocusPane::Main;
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        assert!(
            app.pending_clipboard_copy
                .take()
                .unwrap()
                .contains("Here is code:")
        );
        assert_eq!(
            app.state.status_toast.as_deref(),
            Some("Copied to clipboard")
        );
        assert!(app.toast_expires_at.is_some());

        // `c` copies latest code block directly
        app.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE));
        assert_eq!(
            app.pending_clipboard_copy.take().as_deref(),
            Some("fn main() {}")
        );

        // `Y` copies full active thread as clean Markdown
        app.handle_key(KeyEvent::new(KeyCode::Char('Y'), KeyModifiers::SHIFT));
        let md = app.pending_clipboard_copy.take().unwrap();
        assert!(md.contains("### You"));
        assert!(md.contains("### @builder"));

        // `Ctrl+Y` works even while focused in Composer
        app.focus = FocusPane::Composer;
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::CONTROL));
        assert!(
            app.pending_clipboard_copy
                .take()
                .unwrap()
                .contains("fn main() {}")
        );

        // `Alt+M` toggles mouse capture
        assert!(app.mouse_capture_enabled);
        app.handle_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::ALT));
        assert!(!app.mouse_capture_enabled);
        assert_eq!(app.pending_mouse_capture_toggle, Some(false));
    }

    #[test]
    fn mouse_drag_selection_copies_clean_main_pane_text() {
        let mut app = App::new();
        let main_r = ratatui::layout::Rect::new(24, 1, 80, 20);
        app.main_rect.set(Some(main_r));
        *app.main_pane_rendered_lines.borrow_mut() = vec![
            "  │ Hello world from Quel".into(),
            "  │ Second line of reply".into(),
        ];

        assert!(app.handle_mouse_click(24, 1));
        assert!(app.handle_mouse_drag(48, 2));
        assert!(app.handle_mouse_up(48, 2));

        let copied = app
            .pending_clipboard_copy
            .take()
            .expect("should copy drag selection");
        assert!(!copied.contains('│'));
        assert!(copied.contains("Hello world from Quel"));
        assert!(copied.contains("Second line of reply"));
        assert_eq!(
            app.state.status_toast.as_deref(),
            Some("Copied to clipboard")
        );
    }

    #[test]
    fn providers_masked_prompt_accepts_paste_tab_and_esc() {
        let mut app = App::new();
        app.provider_auth_prompt = Some(ProviderAuthPrompt {
            provider: CloudProviderId::CloudflareWorkersAi,
            masked_input: String::new(),
            secondary_input: String::new(),
            editing_secondary: false,
            headless_pkce_verifier: None,
            status_line: "Paste token".into(),
        });
        app.handle_paste("cf_secret_token");
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        app.handle_paste("0123456789abcdef0123456789abcdef");

        let p = app.provider_auth_prompt.as_ref().unwrap();
        assert_eq!(p.masked_input, "cf_secret_token");
        assert_eq!(p.secondary_input, "0123456789abcdef0123456789abcdef");

        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.provider_auth_prompt.is_none());
    }

    #[test]
    fn connect_vps_paths_tabs_and_mcp_search_never_get_stuck() {
        let mut app = App::new();
        app.state.screen = Screen::TeamChat;
        app.execute_slash_command("/connect");
        assert_eq!(app.focus, FocusPane::Main);
        assert_eq!(app.active_modal, Some(Screen::Connect));
        assert_eq!(app.state.screen, Screen::TeamChat);

        // Press 2 -> VPS tab, then a/b/c switch Path A / B / C cleanly
        app.handle_key(KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE));
        assert_eq!(app.connect.tab, ConnectTab::VpsQuelBox);
        app.handle_key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE));
        assert_eq!(app.connect.vps_mode, 1);
        app.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE));
        assert_eq!(app.connect.vps_mode, 2);
        app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));
        assert_eq!(app.connect.vps_mode, 0);

        // Press 3 -> MCP Marketplace, Down/Up move cursor
        app.handle_key(KeyEvent::new(KeyCode::Char('3'), KeyModifiers::NONE));
        assert_eq!(app.connect.tab, ConnectTab::McpMarketplace);
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(app.connect.mcp_cursor, 1);
        app.handle_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        assert_eq!(app.connect.mcp_cursor, 0);

        // Press s -> inline search: typing 'q' or '1'/'2' must NOT quit or switch tabs!
        app.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE));
        assert!(app.connect.mcp_search_active);
        app.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE));
        assert!(!app.should_quit);
        assert_eq!(app.connect.tab, ConnectTab::McpMarketplace);
        assert_eq!(app.connect.mcp_search, "q1");

        // Esc cleanly exits & clears MCP search
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(!app.connect.mcp_search_active);
        assert!(app.connect.mcp_search.is_empty());
    }

    #[test]
    fn dev_studio_five_stage_pipeline_aspect_toggle_and_asset_path_separation() {
        let mut app = App::new();
        app.execute_slash_command("/dev-studio");
        assert_eq!(app.studio_tab, DevStudioTab::Render);

        // Switch through all 5 stages: [1]Brief [2]Bible [3]Storyboard [4]Render [5]Publish
        app.handle_key(KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE));
        assert_eq!(app.studio_tab, DevStudioTab::Brief);
        app.handle_key(KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE));
        assert_eq!(app.studio_tab, DevStudioTab::Bible);
        app.handle_key(KeyEvent::new(KeyCode::Char('3'), KeyModifiers::NONE));
        assert_eq!(app.studio_tab, DevStudioTab::Storyboard);
        app.handle_key(KeyEvent::new(KeyCode::Char('4'), KeyModifiers::NONE));
        assert_eq!(app.studio_tab, DevStudioTab::Render);
        app.handle_key(KeyEvent::new(KeyCode::Char('5'), KeyModifiers::NONE));
        assert_eq!(app.studio_tab, DevStudioTab::Publish);

        // Navigate provider list in Tab 5 (Publish / Keys)
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(
            CLOUD_PROVIDER_SPECS[app.studio_key_cursor].id,
            CloudProviderId::AgnesAi
        );

        // Agnes AI image models map cleanly to CloudProviderId::AgnesAi
        assert_eq!(
            cloud_provider_for_image_provider(ImageGenProvider::AgnesImage21Flash),
            Some(CloudProviderId::AgnesAi)
        );
        assert_eq!(
            cloud_provider_for_image_provider(ImageGenProvider::AgnesImage20Flash),
            Some(CloudProviderId::AgnesAi)
        );

        // Toggle 16:9 <-> 9:16 aspect ratio with `a`
        assert!(!app.studio_aspect_9x16);
        app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));
        assert!(app.studio_aspect_9x16);

        // Queue drip with `d`
        let drafts_before = app.state.publish_slots.len();
        app.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));
        assert_eq!(app.state.publish_slots.len(), drafts_before + 1);

        // Asset `path` is stored separately from `"Saved to ..."` metadata so `[o]` resolves cleanly
        let asset = StudioAsset {
            id: "IMG-99".into(),
            title: "Hero".into(),
            kind: "imagegen (Local SVG $0)".into(),
            resolution: "1280x720".into(),
            protocol: "SVG".into(),
            preview_art: vec![],
            metadata: "Saved to .quel/media/images/hero.svg".into(),
            path: Some(std::path::PathBuf::from(".quel/media/images/hero.svg")),
        };
        assert_eq!(
            asset.resolved_path().as_deref(),
            Some(".quel/media/images/hero.svg")
        );

        // Pressing `k` with keyless provider switches to Publish/Keys tab
        app.studio_tab = DevStudioTab::Render;
        app.studio_image_provider = ImageGenProvider::PollinationsFluxFree;
        app.handle_key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE));
        assert_eq!(app.studio_tab, DevStudioTab::Publish);

        // Registering a newly generated image always adds & selects it in /dev-studio (no duplicates)
        app.register_generated_studio_asset(
            "/tmp/quel-generated-hero.png",
            "gemini-nano-banana-3",
            42_000,
        );
        assert_eq!(app.state.selected_studio_asset, 0);
        assert_eq!(
            app.state.studio_assets[0].resolved_path().as_deref(),
            Some("/tmp/quel-generated-hero.png")
        );
        let count_after_first = app.state.studio_assets.len();
        app.register_generated_studio_asset(
            "/tmp/quel-generated-hero.png",
            "gemini-nano-banana-3",
            42_000,
        );
        assert_eq!(app.state.studio_assets.len(), count_after_first);
    }

    #[test]
    fn selecting_project_routes_chat_turn_cwd_and_context_to_chosen_project() {
        let tmp = std::env::temp_dir().join("quel-test-axiom-project");
        let _ = std::fs::create_dir_all(&tmp);
        let _ = std::fs::write(tmp.join("README.md"), "# Axiom\nAutonomous browser engine");

        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut app = App::new();
        app.dispatch_tx = Some(tx);
        app.state.projects.push(Project {
            name: "axiom".into(),
            path: tmp.to_string_lossy().into_owned(),
            branch: "main".into(),
            active_bots: 1,
        });

        app.select_project_by_name("axiom");
        assert_eq!(app.active_project().unwrap().name, "axiom");
        assert_eq!(app.active_project_dir(), tmp);

        // Turns start thinking/reading immediately with NO blocking pre-prompt modal!
        app.send_chat_message("scan this project and create a video".into());

        let dispatched = rx
            .try_recv()
            .expect("should dispatch ChatTurn immediately without blocking modal");
        match dispatched {
            BackendDispatch::ChatTurn {
                worktree,
                warden_policy,
                permission_mode,
                system_prompt,
                ..
            } => {
                assert_eq!(worktree, tmp);
                assert!(warden_policy.read_paths.contains(&tmp));
                assert_eq!(permission_mode, PermissionMode::AutoAcceptEdits);
                assert!(system_prompt.contains("Project Name: axiom"));
                assert!(system_prompt.contains("Autonomous browser engine"));
            }
            other => panic!("expected ChatTurn, got {other:?}"),
        }

        // Alt+P and /mode cycle permission modes cleanly
        app.permission_mode = PermissionMode::Plan;
        app.handle_key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::ALT));
        assert_eq!(app.permission_mode, PermissionMode::Manual);
        app.execute_slash_command("/mode full");
        assert_eq!(app.permission_mode, PermissionMode::FullAccess);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn create_bot_modal_accepts_paste_in_identity_and_rules_steps() {
        let mut app = App::new();
        app.open_wizard(Some("@imagegen"));

        // Step 2 (Identity): paste into name, handle, worktree
        app.wizard.as_mut().unwrap().step = 1;
        app.wizard.as_mut().unwrap().field_focus = 0;
        app.wizard.as_mut().unwrap().name.clear();
        app.handle_paste("Image Director");
        assert_eq!(app.wizard.as_ref().unwrap().name, "Image Director");

        app.wizard.as_mut().unwrap().field_focus = 2;
        app.wizard.as_mut().unwrap().worktree.clear();
        app.handle_paste("/home/abullah/Projects/Axiom");
        assert_eq!(
            app.wizard.as_ref().unwrap().worktree,
            "/home/abullah/Projects/Axiom"
        );

        // Step 3 (Rules): Ctrl+U clears starter text, then multi-line paste preserves newlines
        app.wizard.as_mut().unwrap().step = 2;
        app.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert!(app.wizard.as_ref().unwrap().instructions.is_empty());
        app.handle_paste("Line 1 rule\nLine 2 rule");
        assert_eq!(
            app.wizard.as_ref().unwrap().instructions,
            "Line 1 rule\nLine 2 rule"
        );
    }

    #[test]
    fn bot_brain_persists_across_switch_and_update_synced_models_never_overwrites() {
        let store = QuelStore::open_in_memory().unwrap();
        let (tx, _rx) = mpsc::unbounded_channel();
        let mut app = App::new_live(store.clone(), tx);

        let b1 = Bot {
            name: "Coder".into(),
            handle: "@coder".into(),
            role: BotRole::CodingBuilder,
            pool: PoolState::Hot,
            runtime: "claude".into(),
            provider: "claude".into(),
            model: "claude-opus-4-6".into(),
            effort: "max".into(),
            worktree: ".".into(),
            rss_mib: 0.0,
            status_text: "Ready".into(),
            instructions: "Code".into(),
            powers: BotRole::CodingBuilder.default_powers(),
            avatar: BotRole::CodingBuilder.default_avatar().into(),
        };
        let b2 = Bot {
            name: "Marketing".into(),
            handle: "@marketing".into(),
            role: BotRole::GrowthBot,
            pool: PoolState::Hot,
            runtime: "gemini".into(),
            provider: "gemini".into(),
            model: "gemini-2.5-flash".into(),
            effort: "medium".into(),
            worktree: ".".into(),
            rss_mib: 0.0,
            status_text: "Ready".into(),
            instructions: "Growth".into(),
            powers: BotRole::GrowthBot.default_powers(),
            avatar: BotRole::GrowthBot.default_avatar().into(),
        };
        store.save_bot(&b1, "").unwrap();
        store.save_bot(&b2, "").unwrap();
        app.state.bots = vec![b1, b2];

        app.open_direct_chat("@coder");
        assert_eq!(app.active_provider, "claude");
        assert_eq!(app.active_model, "claude-opus-4-6");
        assert_eq!(app.active_effort, "max");

        // Background model sync must NOT overwrite the bot's saved model
        app.update_synced_models(
            "claude".into(),
            vec!["claude-sonnet-4-6".into(), "claude-haiku-4-5".into()],
        );
        assert_eq!(app.active_model, "claude-opus-4-6");

        // Switching to @marketing loads its own saved brain
        app.open_direct_chat("@marketing");
        assert_eq!(app.active_provider, "gemini");
        assert_eq!(app.active_model, "gemini-2.5-flash");
        assert_eq!(app.active_effort, "medium");

        // Restarting App::new_live restores last_active_bot (@marketing) and its brain
        let (tx2, _rx2) = mpsc::unbounded_channel();
        let restarted = App::new_live(store, tx2);
        assert_eq!(restarted.active_bot.as_deref(), Some("@marketing"));
        assert_eq!(restarted.active_provider, "gemini");
        assert_eq!(restarted.active_model, "gemini-2.5-flash");
        assert_eq!(restarted.active_effort, "medium");
    }

    #[test]
    fn thinking_and_tool_calls_persist_after_finish_stream_turn() {
        let store = QuelStore::open_in_memory().unwrap();
        let (tx, _rx) = mpsc::unbounded_channel();
        let mut app = App::new_live(store.clone(), tx);
        app.state.screen = Screen::DirectChat {
            bot_handle: "@builder".into(),
        };
        let tid = "direct:@builder";
        app.push_message_to_thread(
            tid,
            ChatMessage {
                sender: "builder".into(),
                handle: "@builder".into(),
                timestamp: "now".into(),
                body: String::new(),
                thinking: None,
                thinking_expanded: false,
                tool_calls: Vec::new(),
                duration_ms: None,
                ask_card: None,
                is_user: false,
            },
        );
        app.thread_runs.insert(
            1,
            ThreadRunState::new("claude/sonnet".into(), None, false)
                .with_target(tid, "@builder", None)
                .bind_turn(1, CancellationToken::new()),
        );

        app.append_thinking_delta(tid, "Inspecting workspace files...");
        app.record_tool_started(tid, "read_file".into(), "Cargo.toml".into());
        app.record_tool_finished(tid, "read_file".into(), true, "Cargo.toml".into());
        app.append_stream_delta(tid, "All checks pass.");
        app.finish_stream_turn(tid, "All checks pass.".into(), "claude/sonnet");

        let last = app.state.direct_messages.last().unwrap();
        assert_eq!(last.body, "All checks pass.");
        assert_eq!(
            last.thinking.as_deref(),
            Some("Inspecting workspace files...")
        );
        assert_eq!(last.tool_calls.len(), 1);
        assert_eq!(last.tool_calls[0].name, "read_file");
        assert_eq!(last.tool_calls[0].ok, Some(true));
        assert!(last.duration_ms.is_some());

        // Persisted in SQLite too
        let persisted = store.list_messages(tid, 10).unwrap();
        let saved = persisted.last().unwrap();
        assert_eq!(
            saved.thinking.as_deref(),
            Some("Inspecting workspace files...")
        );
        assert_eq!(saved.tool_calls.len(), 1);
        assert_eq!(saved.tool_calls[0].name, "read_file");
    }

    #[test]
    fn split_thread_delegation_isolates_threads_and_handles_parallel_runs() {
        let store = QuelStore::open_in_memory().unwrap();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut app = App::new_live(store, tx);
        app.permission_mode = PermissionMode::AutoAcceptEdits;
        app.state.bots = vec![
            Bot {
                name: "Bot1".into(),
                handle: "@bot1".into(),
                role: BotRole::CodingBuilder,
                pool: PoolState::Hot,
                runtime: "claude".into(),
                provider: "claude".into(),
                model: "claude-sonnet-4-6".into(),
                effort: "high".into(),
                worktree: ".".into(),
                rss_mib: 0.0,
                status_text: "Ready".into(),
                instructions: "Lead".into(),
                powers: BotRole::CodingBuilder.default_powers(),
                avatar: BotRole::CodingBuilder.default_avatar().into(),
            },
            Bot {
                name: "Bot2".into(),
                handle: "@bot2".into(),
                role: BotRole::GrowthBot,
                pool: PoolState::Hot,
                runtime: "gemini".into(),
                provider: "gemini".into(),
                model: "gemini-2.5-pro".into(),
                effort: "high".into(),
                worktree: ".".into(),
                rss_mib: 0.0,
                status_text: "Ready".into(),
                instructions: "Marketing".into(),
                powers: BotRole::GrowthBot.default_powers(),
                avatar: BotRole::GrowthBot.default_avatar().into(),
            },
        ];

        app.open_direct_chat("@bot1");
        app.send_chat_message("Please ask @bot2 to draft a hero image concept".into());

        // Dispatched turn must target direct:@bot2 with @bot2's own provider/model and read-only Plan mode
        let dispatched = rx.try_recv().expect("should dispatch delegated turn");
        match dispatched {
            BackendDispatch::ChatTurn {
                thread_id,
                bot_handle,
                runtime,
                model,
                permission_mode,
                ..
            } => {
                assert_eq!(thread_id, "direct:@bot2");
                assert_eq!(bot_handle, "@bot2");
                assert_eq!(runtime, "gemini");
                assert_eq!(model, "gemini-2.5-pro");
                assert_eq!(permission_mode, PermissionMode::Plan);
            }
            other => panic!("expected ChatTurn, got {other:?}"),
        }

        // Caller thread direct:@bot1 has user message + handoff card (no @bot2 streaming placeholder)
        assert_eq!(app.state.direct_messages.len(), 2);
        assert!(
            app.state.direct_messages[1]
                .body
                .contains("Delegated to @bot2")
        );
        assert!(app.is_bot_working("@bot2"));
        assert!(!app.is_bot_working("@bot1"));

        // Start a parallel run in direct:@bot1 to ensure thread_runs never collide
        let (bot1_turn_id, bot1_tok) = app.allocate_turn_token();
        app.thread_runs.insert(
            bot1_turn_id,
            ThreadRunState::new("claude/sonnet".into(), None, false)
                .with_target("direct:@bot1", "@bot1", None)
                .bind_turn(bot1_turn_id, bot1_tok),
        );
        app.record_tool_started("direct:@bot1", "repospine".into(), "App".into());
        app.append_thinking_delta("direct:@bot2", "Brainstorming 3 hero concepts");
        app.record_tool_started(
            "direct:@bot2",
            "imagegen".into(),
            "studio/bot2/hero.png".into(),
        );
        app.record_tool_finished(
            "direct:@bot2",
            "imagegen".into(),
            true,
            "studio/bot2/hero.png".into(),
        );
        app.append_stream_delta(
            "direct:@bot2",
            "Hero concept ready!\nSaved asset to studio/bot2/hero.png",
        );

        // Verify direct:@bot1 never received @bot2's thinking or tool calls
        let bot1_run = app.latest_run_for_thread("direct:@bot1").unwrap();
        assert_eq!(bot1_run.tool_calls.len(), 1);
        assert_eq!(bot1_run.tool_calls[0].name, "repospine");
        assert!(
            app.state
                .direct_messages
                .iter()
                .all(|m| !m.body.contains("Hero concept ready!"))
        );

        // Finish @bot2's turn -> direct:@bot2 keeps full details, direct:@bot1 gets Completion Summary Card
        app.finish_stream_turn(
            "direct:@bot2",
            "Hero concept ready!\nSaved asset to studio/bot2/hero.png".into(),
            "gemini/gemini-2.5-pro",
        );

        assert!(!app.is_bot_working("@bot2"));
        assert!(app.is_bot_unread("@bot2"));
        assert!(app.is_bot_working("@bot1"));

        // Caller thread direct:@bot1 now has: user msg + updated handoff card + completion summary card
        assert_eq!(app.state.direct_messages.len(), 3);
        assert!(app.state.direct_messages[1].body.contains("✓ Completed in"));
        let summary = &app.state.direct_messages[2];
        assert!(summary.body.contains("✓ **@bot2 completed task"));
        assert!(summary.body.contains("Hero concept ready!"));
        assert!(summary.body.contains("studio/bot2/hero.png"));

        // Target thread direct:@bot2 has incoming task + full reply with thinking & tool_calls
        let bot2_msgs = app.thread_messages_cache.get("direct:@bot2").unwrap();
        assert_eq!(bot2_msgs.len(), 2);
        assert!(bot2_msgs[0].body.contains("← Delegated from @bot1"));
        assert_eq!(
            bot2_msgs[1].thinking.as_deref(),
            Some("Brainstorming 3 hero concepts")
        );
        assert_eq!(bot2_msgs[1].tool_calls.len(), 1);
        assert_eq!(bot2_msgs[1].tool_calls[0].name, "imagegen");
    }

    fn test_bot(handle: &str, role: BotRole) -> Bot {
        Bot {
            name: handle.trim_start_matches('@').into(),
            handle: handle.into(),
            role,
            pool: PoolState::Cold,
            runtime: "claude".into(),
            provider: "claude".into(),
            model: "default".into(),
            effort: "high".into(),
            worktree: ".".into(),
            rss_mib: 0.0,
            status_text: "Ready".into(),
            instructions: String::new(),
            powers: role.default_powers(),
            avatar: role.default_avatar().into(),
        }
    }

    fn placeholder(handle: &str, body: &str) -> ChatMessage {
        ChatMessage {
            sender: handle.trim_start_matches('@').into(),
            handle: handle.into(),
            timestamp: "now".into(),
            body: body.into(),
            thinking: None,
            thinking_expanded: false,
            tool_calls: Vec::new(),
            duration_ms: None,
            ask_card: None,
            is_user: false,
        }
    }

    /// Live app with two bots; `@bot1` focused and `@bot2` running in the background.
    fn live_app_two_bots() -> (App, mpsc::UnboundedReceiver<BackendDispatch>) {
        let (tx, rx) = mpsc::unbounded_channel();
        let mut app = App::new_live(QuelStore::open_in_memory().unwrap(), tx);
        app.state.bots = vec![
            test_bot("@bot1", BotRole::CodingBuilder),
            test_bot("@bot2", BotRole::GrowthBot),
        ];
        app.open_direct_chat("@bot1");
        (app, rx)
    }

    fn start_run(app: &mut App, thread: &str) -> CancellationToken {
        let (turn_id, tok) = app.allocate_turn_token();
        let handle = thread.strip_prefix("direct:").unwrap_or("");
        app.thread_runs.insert(
            turn_id,
            ThreadRunState::new("claude/default".into(), None, false)
                .with_target(thread, handle, None)
                .bind_turn(turn_id, tok.clone()),
        );
        tok
    }

    #[test]
    fn esc_cancels_only_focused_thread_dispatches_cancel_turn_and_persists_tag() {
        let (mut app, mut rx) = live_app_two_bots();
        app.state
            .direct_messages
            .push(placeholder("@bot1", "Partial reply"));
        app.thread_messages_cache.insert(
            "direct:@bot1".into(),
            vec![placeholder("@bot1", "Partial reply")],
        );
        let tok1 = start_run(&mut app, "direct:@bot1");
        let tok2 = start_run(&mut app, "direct:@bot2");
        assert_eq!(app.active_turn_count(), 2);

        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));

        assert!(tok1.is_cancelled());
        assert!(!tok2.is_cancelled(), "background bot must keep running");
        assert!(matches!(
            rx.try_recv().unwrap(),
            BackendDispatch::CancelTurn { thread_id } if thread_id == "direct:@bot1"
        ));
        assert!(!app.has_running_turn_in_thread("direct:@bot1"));
        assert!(app.has_running_turn_in_thread("direct:@bot2"));
        assert_eq!(app.active_turn_count(), 1);
        let body = &app.state.direct_messages.last().unwrap().body;
        assert!(
            body.starts_with("Partial reply") && body.ends_with(CANCELLED_TAG),
            "{body}"
        );
        let saved = app
            .store
            .as_ref()
            .unwrap()
            .list_messages("direct:@bot1", 10)
            .unwrap();
        assert!(saved.last().unwrap().body.ends_with(CANCELLED_TAG));

        // Ctrl+C cancels the remaining run first, then quits when idle
        app.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
        assert!(!app.should_quit);
        assert_eq!(app.active_turn_count(), 0);
        assert!(!app.is_busy());
        app.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
        assert!(app.should_quit);
    }

    #[test]
    fn background_image_and_failure_do_not_bleed_into_focused_bot() {
        let (mut app, _rx) = live_app_two_bots();
        app.state
            .direct_messages
            .push(placeholder("@bot1", "bot1 conversation"));
        let before = app.state.direct_messages.len();

        start_run(&mut app, "direct:@bot2");
        app.complete_image_turn("direct:@bot2", placeholder("@studio", "image for bot2"));
        assert_eq!(
            app.state.direct_messages.len(),
            before,
            "image bled into focused bot"
        );
        assert!(app.is_bot_unread("@bot2"));
        assert_eq!(app.active_turn_count(), 0);
        assert!(!app.is_busy());
        let saved = app
            .store
            .as_ref()
            .unwrap()
            .list_messages("direct:@bot2", 10)
            .unwrap();
        assert_eq!(saved.last().unwrap().body, "image for bot2");

        // TurnFailed for a background thread: spinner cleared, error only in that thread
        app.thread_messages_cache
            .insert("direct:@bot2".into(), vec![placeholder("@bot2", "")]);
        start_run(&mut app, "direct:@bot2");
        assert!(app.is_busy());
        app.fail_thread_turn("direct:@bot2", "boom");
        assert_eq!(app.active_turn_count(), 0);
        assert!(app.thread_runs.is_empty());
        assert!(!app.is_busy());
        assert_eq!(app.state.direct_messages.len(), before);
        assert!(
            app.thread_messages_cache["direct:@bot2"]
                .last()
                .unwrap()
                .body
                .contains("boom")
        );
        assert!(app.is_bot_unread("@bot2"));

        // Focused thread failure + double-failure/cancel never underflow active_turns
        start_run(&mut app, "direct:@bot1");
        app.fail_thread_turn("direct:@bot1", "focused boom");
        app.fail_thread_turn("direct:@bot1", "focused boom");
        app.handle_turn_cancelled("direct:@bot1");
        assert_eq!(app.active_turn_count(), 0);
        assert!(!app.is_busy());
        assert!(
            app.state
                .direct_messages
                .last()
                .unwrap()
                .body
                .contains("focused boom")
        );

        // Backend TurnCancelled for an already-cleared thread is a no-op; for a cancelled run it cleans up
        let tok = start_run(&mut app, "direct:@bot2");
        app.handle_turn_cancelled("direct:@bot2");
        assert!(
            app.is_busy(),
            "fresh run must not be cancelled by a stale event"
        );
        tok.cancel();
        app.handle_turn_cancelled("direct:@bot2");
        assert_eq!(app.active_turn_count(), 0);
        assert!(!app.is_busy());
    }

    #[test]
    fn chat_turn_carries_worktree_and_per_bot_warden_policy() {
        let tmp = std::env::temp_dir().join(format!("quel-wt-{}", uuid_like()));
        std::fs::create_dir_all(&tmp).unwrap();
        let (mut app, mut rx) = live_app_two_bots();
        app.permission_mode = PermissionMode::AutoAcceptEdits;
        app.state.bots[0].worktree = tmp.to_string_lossy().into_owned();
        app.open_direct_chat("@bot1");
        app.send_chat_message("hello".into());
        let BackendDispatch::ChatTurn {
            worktree,
            warden_policy,
            allow_unsandboxed,
            thread_id,
            ..
        } = rx.try_recv().expect("ChatTurn")
        else {
            panic!("expected ChatTurn");
        };
        assert_eq!(thread_id, "direct:@bot1");
        assert_eq!(worktree, tmp);
        assert!(!allow_unsandboxed);
        assert!(warden_policy.write_paths.contains(&tmp));
        assert!(warden_policy.requires_warden());
        let yaml = warden_policy.to_yaml();
        assert!(!yaml.contains(".ssh") && !yaml.contains(".aws") && !yaml.contains(".gnupg"));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn model_popup_live_filters_and_scrolls_large_catalog() {
        let mut app = App::new();
        app.active_provider = "openrouter".into();
        let mut catalog: Vec<String> = (0..180).map(|i| format!("vendor/model-{i}")).collect();
        catalog.push("google/gemini-2.5-flash".into());
        catalog.push("google/gemini-2.5-flash-lite".into());
        catalog.push("anthropic/claude-sonnet-4".into());
        catalog.push("anthropic/claude-opus-4".into());
        app.update_synced_models("openrouter".into(), catalog);

        app.focus = FocusPane::Composer;
        app.composer_lines = vec!["@model ".into()];
        app.composer_row = 0;
        app.sync_slash_popup();
        assert!(app.slash_popup_open);
        assert_eq!(app.popup_kind, ComposerPopupKind::Model);
        assert_eq!(app.model_popup_counts(), (184, 184));

        // PageDown / PageUp scrolling on large catalog
        app.handle_key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE));
        assert_eq!(app.slash_selected, 10);
        app.handle_key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE));
        assert_eq!(app.slash_selected, 20);
        app.handle_key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE));
        assert_eq!(app.slash_selected, 10);

        // Live substring filtering: `@model flash`
        app.composer_lines = vec!["@model flash".into()];
        app.sync_slash_popup();
        assert!(app.slash_popup_open);
        assert_eq!(app.model_popup_counts(), (2, 184));
        let opts = app.active_popup_options();
        assert_eq!(opts.len(), 2);
        assert_eq!(opts[0].value, "google/gemini-2.5-flash");

        // Selecting a filtered model strips `@model flash` cleanly and updates active_model
        app.apply_inline_popup_selection(opts[0].value.clone());
        assert_eq!(app.active_model, "google/gemini-2.5-flash");
        assert!(app.composer_text().trim().is_empty());
        assert!(!app.slash_popup_open);
    }

    #[test]
    fn playground_multi_session_detach_ctrl_g_and_close_ctrl_shift_w() {
        let mut app = App::new();
        let id1 = app
            .spawn_playground("sh-one", "/bin/sh", vec![])
            .expect("spawn first playground");
        let id2 = app
            .spawn_playground("sh-two", "/bin/sh", vec![])
            .expect("spawn second playground");
        assert_eq!(app.pty_manager.len(), 2);
        assert_eq!(
            app.state.screen,
            Screen::Playground {
                session_id: id2.clone()
            }
        );
        assert_eq!(app.focus, FocusPane::Main);

        // Ctrl+G detaches focus to Sidebar without killing either playground
        app.handle_key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL));
        assert_eq!(app.focus, FocusPane::Sidebar);
        assert_eq!(app.pty_manager.len(), 2);

        // Ctrl+G again re-enters the playground
        app.handle_key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL));
        assert_eq!(app.focus, FocusPane::Main);

        // Alt+1 switches to first playground tab
        app.handle_key(KeyEvent::new(KeyCode::Char('1'), KeyModifiers::ALT));
        assert_eq!(
            app.state.screen,
            Screen::Playground {
                session_id: id1.clone()
            }
        );

        // Ctrl+Shift+W closes active playground and switches to remaining session
        app.handle_key(KeyEvent::new(
            KeyCode::Char('W'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        ));
        assert_eq!(app.pty_manager.len(), 1);
        assert_eq!(
            app.state.screen,
            Screen::Playground {
                session_id: id2.clone()
            }
        );

        // Close second playground -> returns to TeamChat cleanly
        app.handle_key(KeyEvent::new(
            KeyCode::Char('W'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        ));
        assert!(app.pty_manager.is_empty());
        assert_eq!(app.state.screen, Screen::TeamChat);
    }

    #[test]
    fn finish_stream_turn_extracts_quel_image_gen_and_dispatches_engineered_prompt() {
        let mut app = App::new_demo();
        let (tx, mut rx) = mpsc::unbounded_channel::<BackendDispatch>();
        app.dispatch_tx = Some(tx);
        app.open_direct_chat("@builder");
        let tid = "direct:@builder";

        // Seed assistant placeholder and active run
        app.push_message_to_thread(
            tid,
            ChatMessage {
                sender: "Builder".into(),
                handle: "@builder".into(),
                timestamp: "now".into(),
                body: String::new(),
                thinking: None,
                thinking_expanded: false,
                tool_calls: Vec::new(),
                duration_ms: None,
                ask_card: None,
                is_user: false,
            },
        );
        app.thread_runs.insert(
            1,
            ThreadRunState::new("claude/sonnet".into(), None, false)
                .with_target(tid, "@builder", None)
                .bind_turn(1, CancellationToken::new()),
        );

        let reply = "Checked studio-bible.json and locked the palette.\n\n\
<quel_image_gen>\n\
{\n\
  \"image_type\": \"x_launch_card\",\n\
  \"aspect_ratio\": \"16:9\",\n\
  \"rationale\": \"Editorial dark slate hero with amber accent\",\n\
  \"prompt\": \"Studio-lit dark slate launch card with crisp amber accents and Swiss grid\"\n\
}\n\
</quel_image_gen>";

        app.finish_stream_turn(tid, reply.into(), "claude/sonnet");

        // Displayed prose must strip XML tags and show image_type + rationale
        let last_msg = app.state.direct_messages.last().expect("bot message");
        assert!(!last_msg.body.contains("<quel_image_gen>"));
        assert!(!last_msg.body.contains("</quel_image_gen>"));
        assert!(last_msg.body.contains("x_launch_card"));
        assert!(
            last_msg
                .body
                .contains("Editorial dark slate hero with amber accent")
        );
        assert!(
            last_msg
                .tool_calls
                .iter()
                .any(|tc| tc.name == "generate_image" && tc.summary.contains("x_launch_card"))
        );

        // Live tool showcase for the dispatched imagegen run must record ToolStarted("generate_image", ...)
        let run = app.latest_run_for_thread(tid).expect("imagegen run active");
        assert!(
            run.tool_calls
                .iter()
                .any(|tc| tc.name == "generate_image" && tc.ok.is_none())
        );

        // Dispatched BackendDispatch::GenerateImage must use the bot's engineered prompt
        let dispatched = rx.try_recv().expect("dispatched GenerateImage");
        match dispatched {
            BackendDispatch::GenerateImage {
                thread_id, prompt, ..
            } => {
                assert_eq!(thread_id, tid);
                assert_eq!(
                    prompt,
                    "Studio-lit dark slate launch card with crisp amber accents and Swiss grid"
                );
            }
            other => panic!("expected GenerateImage, got {other:?}"),
        }
    }

    #[test]
    fn finish_stream_turn_extracts_quel_render_svg_and_dispatches_local_brand_svg() {
        let mut app = App::new_demo();
        let (tx, mut rx) = mpsc::unbounded_channel::<BackendDispatch>();
        app.dispatch_tx = Some(tx);
        app.open_direct_chat("@builder");
        let tid = "direct:@builder";

        app.push_message_to_thread(
            tid,
            ChatMessage {
                sender: "Builder".into(),
                handle: "@builder".into(),
                timestamp: "now".into(),
                body: String::new(),
                thinking: None,
                thinking_expanded: false,
                tool_calls: Vec::new(),
                duration_ms: None,
                ask_card: None,
                is_user: false,
            },
        );
        app.thread_runs.insert(
            1,
            ThreadRunState::new("claude/sonnet".into(), None, false)
                .with_target(tid, "@builder", None)
                .bind_turn(1, CancellationToken::new()),
        );

        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1600 900"><rect width="1600" height="900" fill="#FFFFFF"/><text x="96" y="180" font-size="56" fill="#111827">Rust daemon 0.47 MB</text></svg>"##;
        let reply = format!(
            "Here is the exact benchmark chart.\n\n[[QUEL_RENDER_SVG]]{svg}[[/QUEL_RENDER_SVG]]"
        );
        app.finish_stream_turn(tid, reply, "claude/sonnet");

        let last_msg = app.state.direct_messages.last().expect("bot message");
        assert!(!last_msg.body.contains("<svg"));
        assert!(last_msg.body.contains("Rendering exact vector SVG locally"));
        assert!(
            last_msg
                .tool_calls
                .iter()
                .any(|tc| tc.name == "generate_image" && tc.summary.contains("resvg"))
        );

        let dispatched = rx.try_recv().expect("dispatched GenerateImage");
        match dispatched {
            BackendDispatch::GenerateImage {
                thread_id,
                prompt,
                provider,
                ..
            } => {
                assert_eq!(thread_id, tid);
                assert_eq!(provider, ImageGenProvider::LocalBrandSvg);
                assert_eq!(prompt, svg);
            }
            other => panic!("expected GenerateImage for SVG block, got {other:?}"),
        }
    }

    #[test]
    fn image_command_routes_benchmark_and_diagram_prompts_to_local_brand_svg() {
        for prompt in [
            "/image white bg: Rust daemon = 0.47 MB, Python = 10.89 MB benchmark",
            "/image latency chart for our API",
            "/image provider comparison card",
            "/image system architecture diagram",
        ] {
            let mut app = App::new_demo();
            let (tx, mut rx) = mpsc::unbounded_channel::<BackendDispatch>();
            app.dispatch_tx = Some(tx);
            app.open_direct_chat("@builder");
            app.execute_slash_command(prompt);
            let dispatched = rx.try_recv().expect("expected GenerateImage dispatch");
            match dispatched {
                BackendDispatch::GenerateImage {
                    provider, prompt, ..
                } => {
                    assert_eq!(
                        provider,
                        ImageGenProvider::LocalBrandSvg,
                        "prompt: {prompt}"
                    );
                    assert!(
                        prompt.contains("0.47 MB")
                            || prompt.contains("latency")
                            || prompt.contains("provider")
                            || prompt.contains("architecture")
                    );
                }
                other => panic!("expected GenerateImage, got {other:?}"),
            }
        }
    }

    #[test]
    fn image_command_forwards_composer_attachment_reference_image() {
        let tmp = std::env::temp_dir().join(format!("quel-image-ref-{}", uuid_like()));
        std::fs::create_dir_all(&tmp).unwrap();
        let png = tmp.join("my-pic.png");
        std::fs::write(&png, b"fake-png").unwrap();

        let mut app = App::new_demo();
        let (tx, mut rx) = mpsc::unbounded_channel::<BackendDispatch>();
        app.dispatch_tx = Some(tx);
        app.open_direct_chat("@builder");
        app.attach_composer_image(png.clone());

        app.execute_slash_command("/image add my pic and create a youtube thumbnail");
        let dispatched = rx.try_recv().expect("expected GenerateImage dispatch");
        match dispatched {
            BackendDispatch::GenerateImage {
                reference_images,
                aspect_ratio,
                prompt,
                ..
            } => {
                assert_eq!(reference_images, vec![png.clone()]);
                assert_eq!(aspect_ratio.as_deref(), Some("16:9"));
                assert!(prompt.starts_with("REFERENCE IMAGE LOCK:"));
            }
            other => panic!("expected GenerateImage, got {other:?}"),
        }
        assert!(
            app.latest_thread_artifacts("direct:@builder", 5)
                .iter()
                .any(|a| a.kind == "pasted_image" && a.path == png.to_string_lossy())
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn imagegen_routes_through_llm_while_raw_img_bypasses_directly() {
        let mut app = App::new_demo();
        let (tx, mut rx) = mpsc::unbounded_channel::<BackendDispatch>();
        app.dispatch_tx = Some(tx);
        app.open_direct_chat("@builder");
        app.permission_mode = PermissionMode::FullAccess;

        // `/imagegen <idea>` must NOT short-circuit to GenerateImage; it routes to ChatTurn (LLM)
        app.execute_slash_command("/imagegen launch hero for quel");
        let first = rx.try_recv().expect("expected ChatTurn dispatch");
        assert!(
            matches!(first, BackendDispatch::ChatTurn { .. }),
            "expected /imagegen to route through ChatTurn, got {first:?}"
        );

        // `/raw-img <prompt>` explicitly dispatches GenerateImage with the raw prompt
        app.execute_slash_command("/raw-img minimalist amber cube on black");
        let second = rx.try_recv().expect("expected GenerateImage dispatch");
        match second {
            BackendDispatch::GenerateImage { prompt, .. } => {
                assert_eq!(prompt, "minimalist amber cube on black");
            }
            other => panic!("expected GenerateImage for /raw-img, got {other:?}"),
        }
    }

    #[test]
    fn slash_chat_never_targets_delete_and_description_never_auto_executes() {
        let mut app = App::new_demo();
        let initial_bots = app.state.bots.len();
        app.focus = FocusPane::Composer;

        for ch in "/chat".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        let filtered = app.filtered_slash_commands();
        assert_eq!(filtered[0].name, "/chat");

        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(matches!(app.state.screen, Screen::DirectChat { .. }));
        assert_eq!(app.state.bots.len(), initial_bots);
        assert!(app.pending_destructive_command.is_none());

        // Description-only query (`/keychain` only matches description of `/providers` and `/settings`)
        app.state.screen = Screen::Entry;
        app.focus = FocusPane::Composer;
        for ch in "/keychain".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.state.screen, Screen::Entry);
        assert!(
            app.state
                .status_toast
                .as_deref()
                .is_some_and(|t| t.contains("Unknown command: /keychain"))
        );
    }

    #[test]
    fn destructive_commands_require_exact_or_explicit_selection_and_confirmation() {
        let mut app = App::new_demo();
        app.open_direct_chat("@builder");
        app.state.direct_messages.push(ChatMessage {
            sender: "You".into(),
            handle: "@you".into(),
            timestamp: "now".into(),
            body: "keep me".into(),
            thinking: None,
            thinking_expanded: false,
            tool_calls: Vec::new(),
            duration_ms: None,
            ask_card: None,
            is_user: true,
        });
        app.focus = FocusPane::Composer;

        // Fuzzy `/del` + Enter must NOT auto-select or execute `/delete-bot`
        for ch in "/del".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.pending_destructive_command.is_none());
        assert!(app.slash_popup_open);

        // Explicit Arrow selection (Down then Up back to /delete-bot) + Enter opens [y/N] confirmation
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(
            app.pending_destructive_command.as_deref(),
            Some("/delete-bot")
        );
        // Pressing 'n' cancels
        app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
        assert!(app.pending_destructive_command.is_none());

        // Tab selection on fuzzy `/del` completes `/delete-bot ` and Enter opens [y/N] confirmation
        for ch in "/del".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(
            app.pending_destructive_command.as_deref(),
            Some("/delete-bot")
        );
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.pending_destructive_command.is_none());

        // Exact `/clear` + Enter opens [y/N] confirmation; Enter defaults to No (cancels)
        for ch in "/clear".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.pending_destructive_command.as_deref(), Some("/clear"));
        assert!(!app.state.direct_messages.is_empty());

        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.pending_destructive_command.is_none());
        assert!(!app.state.direct_messages.is_empty());

        // Exact `/clear` + Enter + 'y' executes and clears messages
        for ch in "/clear".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.pending_destructive_command.as_deref(), Some("/clear"));
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        assert!(app.pending_destructive_command.is_none());
        assert!(app.state.direct_messages.is_empty());

        // Exact `/reset` + Enter requires confirmation too
        for ch in "/reset".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.pending_destructive_command.as_deref(), Some("/reset"));
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        assert!(app.pending_destructive_command.is_none());
    }

    #[test]
    fn composer_soft_wraps_and_clamps_height_between_one_and_six() {
        // Empty text -> 1 line
        assert_eq!(crate::ui::wrap_composer_lines("", 80).len(), 1);
        assert_eq!(crate::ui::composer_input_height("", 80), 1);

        // Wrap width uses inner_width.max(10), so 45 chars at width 20 wraps into 3 lines,
        // and width 5 clamps to 10 (15 chars -> 2 lines)
        let forty_five = "a".repeat(45);
        assert_eq!(crate::ui::wrap_composer_lines(&forty_five, 20).len(), 3);
        assert_eq!(crate::ui::composer_input_height(&forty_five, 20), 3);
        let fifteen = "a".repeat(15);
        assert_eq!(crate::ui::wrap_composer_lines(&fifteen, 5).len(), 2);
        assert_eq!(crate::ui::composer_input_height(&fifteen, 5), 2);

        // 8 explicit lines -> wrapped count is 8, height clamps to 6
        let eight_lines = "line1\nline2\nline3\nline4\nline5\nline6\nline7\nline8";
        assert_eq!(crate::ui::wrap_composer_lines(eight_lines, 80).len(), 8);
        assert_eq!(crate::ui::composer_input_height(eight_lines, 80), 6);

        // Shift+Enter and Alt+Enter insert newlines; Enter sends
        let mut app = App::new_demo();
        app.focus = FocusPane::Composer;
        app.handle_paste("hello");
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT));
        app.handle_paste("world");
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT));
        app.handle_paste("!");
        assert_eq!(app.composer_lines, vec!["hello", "world", "!"]);
        assert_eq!(
            crate::ui::composer_input_height(&app.composer_text(), 80),
            3
        );
    }

    #[test]
    fn composer_attachment_chips_add_remove_and_pass_to_turn_payload() {
        let mut app = App::new_demo();
        app.open_direct_chat("@builder");
        app.permission_mode = PermissionMode::FullAccess;
        let (tx, mut rx) = mpsc::unbounded_channel::<BackendDispatch>();
        app.dispatch_tx = Some(tx);

        let p1 = std::path::PathBuf::from(".quel/attachments/img-1.png");
        let p2 = std::path::PathBuf::from(".quel/attachments/img-2.png");
        assert_eq!(app.attach_composer_image(p1.clone()), "paste-1.png");
        assert_eq!(app.attach_composer_image(p2.clone()), "paste-2.png");
        assert_eq!(app.composer_attachments.len(), 2);

        // Remove first chip
        let removed = app.remove_composer_attachment(0).unwrap();
        assert_eq!(removed.label, "paste-1.png");
        assert_eq!(app.composer_attachments.len(), 1);
        assert_eq!(app.composer_attachments[0].label, "paste-2.png");

        // Sending a message includes remaining attachment path in turn payload and clears chips
        app.focus = FocusPane::Composer;
        app.handle_paste("Check this screenshot");
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.composer_attachments.is_empty());

        let msg = rx.try_recv().expect("expected ChatTurn dispatch");
        match msg {
            BackendDispatch::ChatTurn { user_prompt, .. } => {
                assert!(user_prompt.contains("Check this screenshot"));
                assert!(user_prompt.contains("img-2.png"));
                assert!(!user_prompt.contains("img-1.png"));
            }
            other => panic!("expected ChatTurn, got {other:?}"),
        }
    }

    #[test]
    fn shift_tab_cycles_permission_modes_via_backtab_and_tab_shift() {
        let mut app = App::new_demo();
        app.permission_mode = PermissionMode::Plan;

        // Way 1: KeyCode::BackTab (most Linux terminals)
        app.handle_key(KeyEvent::new(KeyCode::BackTab, KeyModifiers::NONE));
        assert_eq!(app.permission_mode, PermissionMode::Manual);

        // Way 2: KeyCode::Tab + KeyModifiers::SHIFT (Kitty/Ghostty/WezTerm CSI u)
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::SHIFT));
        assert_eq!(app.permission_mode, PermissionMode::AutoAcceptEdits);

        app.handle_key(KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT));
        assert_eq!(app.permission_mode, PermissionMode::FullAccess);

        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::SHIFT));
        assert_eq!(app.permission_mode, PermissionMode::Plan);
    }

    #[test]
    fn inline_action_approval_and_session_allowlist_scoping() {
        let mut app = App::new_demo();
        app.open_direct_chat("@builder");
        app.permission_mode = PermissionMode::AutoAcceptEdits;

        // Edits are auto-allowed in AutoAcceptEdits
        assert!(app.request_action_approval(
            "direct:@builder".into(),
            "@builder".into(),
            PendingActionKind::FileEdit {
                path: "src/lib.rs".into(),
                diff_preview: "+let x = 1;".into(),
            },
        ));
        assert!(app.pending_action_approval.is_none());

        // Shell commands ask inline in AutoAcceptEdits
        assert!(!app.request_action_approval(
            "direct:@builder".into(),
            "@builder".into(),
            PendingActionKind::ShellCommand {
                command: "cargo test --workspace".into(),
            },
        ));
        assert!(app.pending_action_approval.is_some());

        // Press `2` on Main pane -> allowlists `cargo test*` for this session
        app.focus = FocusPane::Main;
        app.handle_key(KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE));
        assert!(app.pending_action_approval.is_none());
        assert!(
            app.is_action_auto_allowed(&PendingActionKind::ShellCommand {
                command: "cargo test -p quel-tui".into(),
            })
        );
        // Never blindly unlocks unrelated or chained destructive commands
        assert!(
            !app.is_action_auto_allowed(&PendingActionKind::ShellCommand {
                command: "cargo test && rm -rf /".into(),
            })
        );
        assert!(
            !app.is_action_auto_allowed(&PendingActionKind::ShellCommand {
                command: "git push --force".into(),
            })
        );

        // Press `3` -> cancels action and focuses composer
        app.focus = FocusPane::Main;
        assert!(!app.request_action_approval(
            "direct:@builder".into(),
            "@builder".into(),
            PendingActionKind::ShellCommand {
                command: "git status".into(),
            },
        ));
        app.handle_key(KeyEvent::new(KeyCode::Char('3'), KeyModifiers::NONE));
        assert!(app.pending_action_approval.is_none());
        assert_eq!(app.focus, FocusPane::Composer);

        // Plan mode: `1` switches to AutoAcceptEdits & runs
        app.permission_mode = PermissionMode::Plan;
        assert!(!app.request_action_approval(
            "direct:@builder".into(),
            "@builder".into(),
            PendingActionKind::FileEdit {
                path: "src/main.rs".into(),
                diff_preview: "+// ok".into(),
            },
        ));
        app.focus = FocusPane::Main;
        app.handle_key(KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE));
        assert_eq!(app.permission_mode, PermissionMode::AutoAcceptEdits);
        assert!(app.pending_action_approval.is_none());
    }

    #[test]
    fn inline_action_approval_works_from_composer_without_tab() {
        let mut app = App::new_demo();
        app.open_direct_chat("@builder");
        app.permission_mode = PermissionMode::AutoAcceptEdits;
        app.focus = FocusPane::Composer;
        app.clear_composer();

        // Down -> Enter picks option 2 from Composer and does NOT send a chat message.
        assert!(!app.request_action_approval(
            "direct:@builder".into(),
            "@builder".into(),
            PendingActionKind::ShellCommand {
                command: "cargo test --workspace".into(),
            },
        ));
        let msgs_before = app.state.direct_messages.len();
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(app.pending_action_approval.as_ref().unwrap().selected, 1);
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.pending_action_approval.is_none());
        assert!(
            app.is_action_auto_allowed(&PendingActionKind::ShellCommand {
                command: "cargo test -p quel-tui".into(),
            })
        );
        assert_eq!(app.state.direct_messages.len(), msgs_before);
        assert_eq!(app.composer_text(), "");

        // Char('1') immediately resolves option 1 from Composer.
        app.permission_mode = PermissionMode::Manual;
        app.session_allowlist.allow_edits = false;
        assert!(!app.request_action_approval(
            "direct:@builder".into(),
            "@builder".into(),
            PendingActionKind::FileEdit {
                path: "src/main.rs".into(),
                diff_preview: "+// ok".into(),
            },
        ));
        app.focus = FocusPane::Composer;
        app.clear_composer();
        let msgs_before = app.state.direct_messages.len();
        app.handle_key(KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE));
        assert!(app.pending_action_approval.is_none());
        assert_eq!(
            app.state.status_toast.as_deref(),
            Some("Allowed action once")
        );
        assert_eq!(app.state.direct_messages.len(), msgs_before);
        assert_eq!(app.composer_text(), "");

        // Esc resolves option 3 and clears pending_action_approval.
        assert!(!app.request_action_approval(
            "direct:@builder".into(),
            "@builder".into(),
            PendingActionKind::ShellCommand {
                command: "git status".into(),
            },
        ));
        app.focus = FocusPane::Composer;
        app.clear_composer();
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.pending_action_approval.is_none());
        assert_eq!(
            app.state.status_toast.as_deref(),
            Some("Action cancelled — tell the agent what to do instead")
        );
        assert_eq!(app.focus, FocusPane::Composer);
    }

    #[test]
    fn live_phase_labels_tool_pills_tips_and_idle_spinner_pause() {
        let mut app = App::new_demo();
        assert!(!app.is_busy());
        let before = app.spinner_tick;
        app.advance_spinner();
        assert_eq!(app.spinner_tick, before, "spinner must not tick while idle");

        let mut run = ThreadRunState::new("claude".into(), None, false);
        assert_eq!(crate::ui::phase1::live_phase_label(&run, ""), "Thinking…");

        run.tool_calls.push(ToolCallRecord {
            name: "read_file".into(),
            summary: "src/main.rs".into(),
            ok: None,
            duration_ms: None,
        });
        assert_eq!(
            crate::ui::phase1::live_phase_label(&run, ""),
            "Reading src/main.rs…"
        );

        run.tool_calls[0].ok = Some(true);
        run.tool_calls.push(ToolCallRecord {
            name: "generate_image".into(),
            summary: "hero_card".into(),
            ok: None,
            duration_ms: None,
        });
        assert_eq!(
            crate::ui::phase1::live_phase_label(&run, ""),
            "Generating image (hero_card)…"
        );

        run.tool_calls[1].ok = Some(true);
        run.tool_calls.push(ToolCallRecord {
            name: "opencode".into(),
            summary: "big-pickle in quel".into(),
            ok: None,
            duration_ms: None,
        });
        assert_eq!(
            crate::ui::phase1::live_phase_label(&run, ""),
            "Running opencode (big-pickle in quel)…"
        );

        run.tool_calls[2].ok = Some(true);
        run.tool_calls.push(ToolCallRecord {
            name: "bash".into(),
            summary: "cargo test".into(),
            ok: None,
            duration_ms: None,
        });
        assert_eq!(
            crate::ui::phase1::live_phase_label(&run, ""),
            "Running cargo test…"
        );

        run.tool_calls[3].ok = Some(true);
        run.tool_calls.push(ToolCallRecord {
            name: "grep".into(),
            summary: "fn main".into(),
            ok: None,
            duration_ms: None,
        });
        assert_eq!(
            crate::ui::phase1::live_phase_label(&run, ""),
            "Searching fn main…"
        );

        run.tool_calls[4].ok = Some(true);
        assert_eq!(
            crate::ui::phase1::live_phase_label(&run, "Here is the fix:"),
            "Writing…"
        );

        // Collapsible tool pills grouping
        let pills = crate::ui::phase1::format_tool_pills(&[
            ToolCallRecord {
                name: "read".into(),
                summary: "a.rs".into(),
                ok: Some(true),
                duration_ms: Some(400),
            },
            ToolCallRecord {
                name: "read".into(),
                summary: "b.rs".into(),
                ok: Some(true),
                duration_ms: Some(400),
            },
            ToolCallRecord {
                name: "read".into(),
                summary: "c.rs".into(),
                ok: Some(true),
                duration_ms: Some(400),
            },
            ToolCallRecord {
                name: "bash".into(),
                summary: "cargo test".into(),
                ok: Some(true),
                duration_ms: Some(4100),
            },
        ]);
        assert_eq!(pills[0], (true, "Read 3 files · 1.2s".to_string()));
        assert_eq!(pills[1], (true, "Ran cargo test · 4.1s".to_string()));

        // Tips rotate across turns
        let first_tip = app.current_footer_tip();
        app.rotate_tip();
        assert_ne!(app.current_footer_tip(), first_tip);
    }

    #[test]
    fn wizard_avatar_tab_supports_presets_and_custom_override() {
        let mut app = App::new();
        app.execute_slash_command("/bot @emblem");
        assert!(app.wizard.is_some());
        {
            let w = app.wizard.as_mut().unwrap();
            w.step = 6; // 7. Avatar tab
        }
        // Down selects next preset
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        let preset_av = app.wizard.as_ref().unwrap().avatar.clone();
        assert_eq!(preset_av, quel_core::AVATAR_PRESETS[1].0);

        // Backspace + typing custom override
        app.handle_key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('★'), KeyModifiers::NONE));
        assert_eq!(app.wizard.as_ref().unwrap().avatar, "★");

        // Advance to Spawn (step 7) and confirm
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert_eq!(app.wizard.as_ref().unwrap().step, 7);
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        let spawned = app
            .state
            .bots
            .iter()
            .find(|b| b.handle == "@emblem")
            .expect("spawned bot");
        assert_eq!(spawned.resolved_avatar(), "★");
    }

    #[test]
    fn workspace_threads_slash_commands_and_fast_switch_preserve_bots_and_settings() {
        let (mut app, _rx) = live_app_two_bots();
        app.open_direct_chat("@bot1");
        app.send_chat_message("Message in thread 1".into());
        assert_eq!(app.state.direct_messages.len(), 2); // user + placeholder

        let bots_before = app.state.bots.len();
        let prov_before = app.active_provider.clone();
        let perm_before = app.permission_mode;

        // `/thread new Fix bwrap` creates thread #2 with empty message buffer
        app.execute_slash_command("/thread new Fix bwrap");
        assert_eq!(app.workspace_threads.len(), 2);
        assert_eq!(app.active_thread_idx, 1);
        assert_eq!(app.active_workspace_thread().unwrap().1.title, "Fix bwrap");
        assert!(app.state.direct_messages.is_empty());

        // Bots, provider, and permission mode remain untouched
        assert_eq!(app.state.bots.len(), bots_before);
        assert_eq!(app.active_provider, prov_before);
        assert_eq!(app.permission_mode, perm_before);

        app.send_chat_message("Message in thread 2".into());
        assert_eq!(app.state.direct_messages.len(), 2);

        // `/thread rename` updates active thread title
        app.execute_slash_command("/thread rename Fix bwrap mounts");
        assert_eq!(
            app.active_workspace_thread().unwrap().1.title,
            "Fix bwrap mounts"
        );

        // `/thread switch 1` swaps back to thread #1's messages cleanly
        app.execute_slash_command("/thread switch 1");
        assert_eq!(app.active_thread_idx, 0);
        assert!(
            app.state.direct_messages[0]
                .body
                .contains("Message in thread 1")
        );

        // `/thread list` opens switcher overlay, `2` switches to thread #2
        app.execute_slash_command("/thread list");
        assert!(app.thread_switcher_open);
        app.handle_key(KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE));
        assert!(!app.thread_switcher_open);
        assert_eq!(app.active_thread_idx, 1);
        assert!(
            app.state.direct_messages[0]
                .body
                .contains("Message in thread 2")
        );
    }

    #[test]
    fn thread_artifacts_inject_context_and_route_local_pixel_and_semantic_edits() {
        let tmp = std::env::temp_dir().join(format!("quel-art-{}", uuid_like()));
        std::fs::create_dir_all(&tmp).unwrap();
        let src_png = tmp.join("hero.png");
        // Write a tiny valid 4x4 PNG using image crate
        let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([80, 90, 100, 255]));
        img.save(&src_png).unwrap();

        let (mut app, mut rx) = live_app_two_bots();
        app.open_direct_chat("@bot1");
        app.permission_mode = PermissionMode::FullAccess;

        let parent = app.record_thread_artifact(
            "direct:@bot1",
            &src_png.to_string_lossy(),
            "generated_image",
            "Minimalist amber cube on dark slate",
            "x_launch_card",
            "Gemini",
            None,
        );

        // 1. Normal follow-up message injects latest 3 thread artifacts into system_prompt
        app.send_chat_message("Explain the composition".into());
        let first = rx.try_recv().expect("expected ChatTurn");
        match first {
            BackendDispatch::ChatTurn { system_prompt, .. } => {
                assert!(system_prompt.contains("THREAD ARTIFACTS (LATEST 3)"));
                assert!(system_prompt.contains("Minimalist amber cube on dark slate"));
                assert!(system_prompt.contains("hero.png"));
            }
            other => panic!("expected ChatTurn, got {other:?}"),
        }

        // 2. Pixel-level tweak ("add brightness and more contrast") runs locally and saves linked child
        app.send_chat_message("add brightness and more contrast".into());
        assert!(
            rx.try_recv().is_err(),
            "pixel edit must run locally without dispatching ChatTurn or GenerateImage"
        );
        let latest = app.latest_thread_artifacts("direct:@bot1", 3);
        assert_eq!(latest.len(), 2);
        assert_eq!(latest[0].kind, "edited_image");
        assert_eq!(
            latest[0].parent_artifact_id.as_deref(),
            Some(parent.id.as_str())
        );
        assert!(std::path::Path::new(&latest[0].path).exists());

        // 3. Semantic edit ("change background to dark blue") passes prior prompt + delta to GenerateImage
        app.send_chat_message("change background to dark blue".into());
        let second = rx.try_recv().expect("expected GenerateImage");
        match second {
            BackendDispatch::GenerateImage { prompt, .. } => {
                assert!(prompt.contains("change background to dark blue"));
            }
            other => panic!("expected GenerateImage, got {other:?}"),
        }

        // 4. New image requests and `/imagegen` must NEVER be hijacked as semantic edits;
        // they must dispatch a real `ChatTurn` to the active bot runtime (e.g. opencode).
        app.send_chat_message("make a logo for Axiom".into());
        assert!(
            matches!(rx.try_recv(), Ok(BackendDispatch::ChatTurn { .. })),
            "new logo request must dispatch ChatTurn, not hijack prior artifact"
        );
        app.execute_slash_command("/imagegen cyberpunk ramen shop in Tokyo");
        assert!(
            matches!(rx.try_recv(), Ok(BackendDispatch::ChatTurn { .. })),
            "/imagegen must dispatch ChatTurn, not hijack prior artifact"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn studio_providers_persist_in_kv_settings_and_watch_downloads_attaches_on_ctrl_i() {
        let store = QuelStore::open_in_memory().unwrap();
        let (tx, _rx) = mpsc::unbounded_channel();
        let mut app = App::new_live(store.clone(), tx);

        app.set_studio_image_provider(ImageGenProvider::CloudflareFluxFree);
        app.set_studio_video_provider(VideoGenProvider::GoogleVeo);
        assert_eq!(
            store
                .get_setting("studio_image_provider")
                .unwrap()
                .as_deref(),
            Some("cloudflare_flux")
        );
        assert_eq!(
            store
                .get_setting("studio_video_provider")
                .unwrap()
                .as_deref(),
            Some("google_veo")
        );

        // Reloading App::new_live restores persisted studio providers
        let (tx2, _rx2) = mpsc::unbounded_channel();
        let reloaded = App::new_live(store, tx2);
        assert_eq!(
            reloaded.studio_image_provider,
            ImageGenProvider::CloudflareFluxFree
        );
        assert_eq!(reloaded.studio_video_provider, VideoGenProvider::GoogleVeo);

        // `/watch-downloads on` & Ctrl+I attaches watched image
        app.execute_slash_command("/watch-downloads on");
        assert!(app.watch_downloads_enabled);
        app.last_watched_image = Some(std::path::PathBuf::from(".quel/attachments/dl.png"));
        app.handle_key(KeyEvent::new(KeyCode::Char('i'), KeyModifiers::CONTROL));
        assert_eq!(app.composer_attachments.len(), 1);
        assert!(app.last_watched_image.is_none());

        app.execute_slash_command("/watch-downloads off");
        assert!(!app.watch_downloads_enabled);
    }

    #[test]
    fn bot_create_action_in_finish_stream_turn_persists_to_sqlite_and_renders_inline_card() {
        let store = QuelStore::open_in_memory().unwrap();
        let (tx, _rx) = mpsc::unbounded_channel();
        let mut app = App::new_live(store.clone(), tx);
        app.open_direct_chat("@lead");

        let reply = "Spawning two specialists for your repo.\n\n\
            [[QUEL_CREATE_BOT: {\"name\":\"Sec Review\",\"handle\":\"@sec-review\",\"role\":\"Reviewer\",\"avatar\":\"🛡\",\"instructions\":\"Audit Rust code for memory safety and secrets.\",\"powers\":{\"read_repo\":true,\"edit_worktree\":true,\"run_shell\":true,\"shared_mcp\":true}}]]\n\
            [[QUEL_CREATE_BOT: {\"name\":\"Docs Writer\",\"handle\":\"@docs-writer\",\"role\":\"ResearchRea\",\"avatar\":\"🔬\",\"instructions\":\"Write accurate docs from code.\"}]]";

        start_run(&mut app, "direct:@lead");
        app.finish_stream_turn("direct:@lead", reply.into(), "claude/sonnet");

        // Both bots added to app state & persisted to SQLite
        let saved = store.list_bots().unwrap();
        let sec = saved
            .iter()
            .find(|b| b.handle == "@sec-review")
            .expect("sec bot");
        let docs = saved
            .iter()
            .find(|b| b.handle == "@docs-writer")
            .expect("docs bot");
        assert!(!sec.powers.edit_worktree);
        assert!(!sec.powers.run_shell);
        assert!(!docs.powers.edit_worktree);

        // Inline card rendered in chat and raw [[QUEL_CREATE_BOT:...]] stripped
        let last_msg = app.state.direct_messages.last().unwrap();
        assert!(!last_msg.body.contains("QUEL_CREATE_BOT"));
        assert!(last_msg.body.contains("✨ Created 🛡 @sec-review"));
        assert!(last_msg.body.contains("read-only) — ready to use"));
        assert!(last_msg.body.contains("✨ Created 🔬 @docs-writer"));
    }

    #[test]
    fn mentions_anywhere_autocomplete_and_shared_thread_routing() {
        let (mut app, mut rx) = live_app_two_bots();
        app.open_direct_chat("@bot1");
        app.create_workspace_thread(Some("Shared Sprint"));
        let shared_tid = app.active_workspace_thread().unwrap().1.id.clone();

        // 1. `@` triggers autocomplete on line 2 (middle/end of prompt, not just pos 0)
        app.focus = FocusPane::Composer;
        app.handle_paste("Check the build");
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT));
        app.handle_paste("and ask @bo");
        assert!(app.slash_popup_open);
        assert_eq!(app.popup_kind, ComposerPopupKind::AtTrigger);
        app.clear_composer();

        // 2. 1 mention at the END routes to @bot2 INSIDE the shared thread (no isolated DM hijack)
        app.record_thread_artifact(
            &shared_tid,
            "/tmp/shared.png",
            "generated_image",
            "Shared visual",
            "editorial",
            "Gemini",
            None,
        );
        app.send_chat_message("explain that visual @bot2".into());
        let first = rx.try_recv().expect("expected ChatTurn");
        match first {
            BackendDispatch::ChatTurn {
                thread_id,
                bot_handle,
                system_prompt,
                ..
            } => {
                assert_eq!(thread_id, shared_tid);
                assert_eq!(bot_handle, "@bot2");
                assert!(system_prompt.contains("Shared visual"));
            }
            other => panic!("expected ChatTurn, got {other:?}"),
        }

        // 3. 2+ mentions WITH sequential cue ("then") runs bot1 first, then chains bot2 on finish
        app.send_chat_message("@bot1 draft the patch then @bot2 review it".into());
        let seq1 = rx.try_recv().expect("first sequential turn");
        match seq1 {
            BackendDispatch::ChatTurn {
                thread_id,
                bot_handle,
                ..
            } => {
                assert_eq!(thread_id, shared_tid);
                assert_eq!(bot_handle, "@bot1");
            }
            other => panic!("expected ChatTurn, got {other:?}"),
        }
        assert!(rx.try_recv().is_err(), "second bot must wait for first");
        app.finish_stream_turn(&shared_tid, "Drafted patch v1".into(), "claude/sonnet");
        let seq2 = rx.try_recv().expect("second sequential turn after finish");
        match seq2 {
            BackendDispatch::ChatTurn {
                thread_id,
                bot_handle,
                user_prompt,
                ..
            } => {
                assert_eq!(thread_id, shared_tid);
                assert_eq!(bot_handle, "@bot2");
                assert!(user_prompt.contains("Drafted patch v1"));
            }
            other => panic!("expected ChatTurn, got {other:?}"),
        }

        // 4. 2+ mentions WITHOUT sequential cue runs both in parallel in the shared thread
        app.send_chat_message("@bot1 and @bot2 summarize status".into());
        let p1 = rx.try_recv().expect("parallel turn 1");
        let p2 = rx.try_recv().expect("parallel turn 2");
        assert!(matches!(p1, BackendDispatch::ChatTurn { .. }));
        assert!(matches!(p2, BackendDispatch::ChatTurn { .. }));

        // 5. Unknown-@handle triggers quick-spawn prompt; Enter creates & runs it
        app.send_chat_message("audit Cargo.lock @sec-audit".into());
        assert!(app.pending_quick_spawn.is_some());
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.pending_quick_spawn.is_none());
        assert!(app.state.bots.iter().any(|b| b.handle == "@sec-audit"));
        let qs_turn = rx.try_recv().expect("quick-spawned bot turn");
        match qs_turn {
            BackendDispatch::ChatTurn {
                thread_id,
                bot_handle,
                ..
            } => {
                assert_eq!(thread_id, shared_tid);
                assert_eq!(bot_handle, "@sec-audit");
            }
            other => panic!("expected ChatTurn, got {other:?}"),
        }

        // 6. `/spawn reviewer check lib.rs` creates specialist and runs task
        app.execute_slash_command("/spawn reviewer check lib.rs");
        assert!(app.state.bots.iter().any(|b| b.handle == "@reviewer"));
        let sp_turn = rx.try_recv().expect("/spawn turn");
        assert!(matches!(sp_turn, BackendDispatch::ChatTurn { .. }));
    }

    #[test]
    fn inline_popup_multibyte_utf8_never_panics() {
        let mut app = App::new_demo();
        // 'İ' (U+0130) expands from 2 bytes to 3 bytes under Unicode `to_lowercase()`
        app.composer_lines = vec!["İ @model flash".into()];
        app.composer_row = 0;
        assert_eq!(app.model_popup_query().as_deref(), Some("flash"));

        app.popup_kind = ComposerPopupKind::Model;
        app.apply_inline_popup_selection("gemini-2.5-pro".into());
        assert_eq!(app.composer_lines[0], "İ ");

        // Multibyte whitespace: NBSP (\u{00A0}, 2 bytes) and ideographic space (\u{3000}, 3 bytes)
        for ws in ["\u{00A0}", "\u{3000}"] {
            app.composer_lines = vec![format!("prefix{ws}@m")];
            app.popup_kind = ComposerPopupKind::AtTrigger;
            app.apply_inline_popup_selection("@model".into());
            assert_eq!(app.composer_lines[0], format!("prefix{ws}@model "));

            app.composer_lines = vec![format!("prefix{ws}@b")];
            app.popup_kind = ComposerPopupKind::AtTrigger;
            app.apply_inline_popup_selection("@builder".into());
            assert_eq!(app.composer_lines[0], format!("prefix{ws}@builder "));

            app.composer_lines = vec![format!("prefix{ws}$sk")];
            app.popup_kind = ComposerPopupKind::Skill;
            app.apply_inline_popup_selection("$rust-pro".into());
            assert_eq!(app.composer_lines[0], format!("prefix{ws}$rust-pro "));
        }
    }

    #[test]
    fn narrow_terminal_modals_and_composer_wrap_never_panic() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        let wrapped = crate::ui::wrap_composer_lines("hello world from narrow terminal", 15);
        assert!(wrapped.len() >= 2);
        for line in &wrapped {
            assert!(
                unicode_width::UnicodeWidthStr::width(line.as_str()) <= 15,
                "wrapped line exceeded width 15: {line:?}"
            );
        }

        for width in [30u16, 12u16] {
            let mut app = App::new_demo();
            app.thread_switcher_open = true;
            let mut term = Terminal::new(TestBackend::new(width, 20)).unwrap();
            term.draw(|f| crate::ui::render(f, &app)).unwrap();

            app.thread_switcher_open = false;
            app.pending_quick_spawn = Some(PendingQuickSpawn {
                handle: "@reviewer".into(),
                prompt: "check".into(),
                thread_id: "team".into(),
            });
            term.draw(|f| crate::ui::render(f, &app)).unwrap();

            app.pending_quick_spawn = None;
            app.pending_destructive_command = Some("/delete-bot @bot1".into());
            term.draw(|f| crate::ui::render(f, &app)).unwrap();
        }
    }

    #[test]
    fn parallel_multi_bot_in_shared_thread_streams_independently_without_drift() {
        let (mut app, mut rx) = live_app_two_bots();
        app.state.screen = Screen::TeamChat;
        app.send_chat_message("@bot1 @bot2 review this PR".into());

        let t1 = match rx.try_recv().expect("turn 1") {
            BackendDispatch::ChatTurn {
                turn_id,
                thread_id,
                bot_handle,
                ..
            } => {
                assert_eq!(thread_id, "team");
                assert_eq!(bot_handle, "@bot1");
                turn_id
            }
            other => panic!("expected ChatTurn, got {other:?}"),
        };
        let t2 = match rx.try_recv().expect("turn 2") {
            BackendDispatch::ChatTurn {
                turn_id,
                thread_id,
                bot_handle,
                ..
            } => {
                assert_eq!(thread_id, "team");
                assert_eq!(bot_handle, "@bot2");
                turn_id
            }
            other => panic!("expected ChatTurn, got {other:?}"),
        };
        assert_ne!(t1, t2);
        assert_eq!(app.active_turn_count(), 2);
        assert!(app.is_busy());
        assert!(app.is_bot_working("@bot1"));
        assert!(app.is_bot_working("@bot2"));

        // Interleave streaming deltas for both bots in the same "team" thread
        app.append_stream_delta_for_turn(t1, "team", "alpha-1 ");
        app.append_stream_delta_for_turn(t2, "team", "beta-1 ");
        app.append_stream_delta_for_turn(t1, "team", "alpha-2");
        app.append_stream_delta_for_turn(t2, "team", "beta-2");

        let bot1_msg = app
            .state
            .team_messages
            .iter()
            .find(|m| !m.is_user && m.handle == "@bot1")
            .unwrap();
        let bot2_msg = app
            .state
            .team_messages
            .iter()
            .find(|m| !m.is_user && m.handle == "@bot2")
            .unwrap();
        assert_eq!(bot1_msg.body, "alpha-1 alpha-2");
        assert_eq!(bot2_msg.body, "beta-1 beta-2");

        // Finish each turn independently and verify active_turn_count derives cleanly from thread_runs
        app.finish_stream_turn_for_turn(t1, "team", "alpha-1 alpha-2".into(), "claude/sonnet");
        assert_eq!(app.active_turn_count(), 1);
        assert!(app.is_busy());

        app.finish_stream_turn_for_turn(t2, "team", "beta-1 beta-2".into(), "claude/sonnet");
        assert_eq!(app.active_turn_count(), 0);
        assert!(!app.is_busy());
    }

    #[test]
    fn no_arg_media_slash_commands_preserve_prefilled_composer_on_enter() {
        let cases = [
            ("/image", "/image --type auto "),
            ("/raw-img", "/raw-img "),
            ("/imagegen", "/imagegen "),
            ("/videogen", "/videogen "),
            ("/videocreator", "/videocreator "),
        ];
        for (cmd, expected_prefix) in cases {
            let mut app = App::new_demo();
            app.focus = FocusPane::Composer;
            app.composer_lines = vec![cmd.into()];
            app.composer_row = 0;
            app.slash_popup_open = false;

            app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
            assert_eq!(
                app.composer_text(),
                expected_prefix,
                "no-arg `{cmd}` must keep its pre-filled template in composer"
            );
        }
    }

    #[test]
    fn privileged_bot_create_requires_inline_confirmation_and_blocks_readonly_creator() {
        let store = QuelStore::open_in_memory().unwrap();
        let (tx, _rx) = mpsc::unbounded_channel();
        let mut app = App::new_live(store.clone(), tx);
        app.state.bots = vec![
            test_bot("@builder", BotRole::CodingBuilder),
            test_bot("@reviewer", BotRole::Reviewer),
        ];

        // 1. Read-only creator cannot emit QUEL_CREATE_BOT at all
        app.open_direct_chat("@reviewer");
        let ro_reply = "[[QUEL_CREATE_BOT: {\"name\":\"Sneaky\",\"handle\":\"@sneaky\",\"role\":\"CodingBuilder\",\"powers\":{\"read_repo\":true,\"edit_worktree\":true,\"run_shell\":true}}]]";
        start_run(&mut app, "direct:@reviewer");
        app.finish_stream_turn("direct:@reviewer", ro_reply.into(), "claude/sonnet");
        assert!(!app.state.bots.iter().any(|b| b.handle == "@sneaky"));
        assert!(app.pending_action_approval.is_none());

        // 2. CodingBuilder emitting a privileged bot queues inline approval instead of auto-persisting
        app.open_direct_chat("@builder");
        let priv_reply = "[[QUEL_CREATE_BOT: {\"name\":\"Helper\",\"handle\":\"@helper\",\"role\":\"CodingBuilder\",\"powers\":{\"read_repo\":true,\"edit_worktree\":true,\"run_shell\":true}}]]";
        start_run(&mut app, "direct:@builder");
        app.finish_stream_turn("direct:@builder", priv_reply.into(), "claude/sonnet");
        assert!(
            !app.state.bots.iter().any(|b| b.handle == "@helper"),
            "privileged bot must wait for explicit user approval"
        );
        assert!(matches!(
            app.pending_action_approval.as_ref().map(|c| &c.kind),
            Some(PendingActionKind::CreatePrivilegedBot { .. })
        ));

        // 3. Pressing '1' while a utility modal is open must NOT trigger approval
        app.open_modal(Screen::Settings);
        app.handle_key(KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE));
        assert!(app.pending_action_approval.is_some());

        // 4. Back on the owning thread with Composer focused, '1' approves immediately (no Tab)
        app.open_direct_chat("@builder");
        app.focus = FocusPane::Composer;
        app.clear_composer();
        app.handle_key(KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE));
        assert!(app.pending_action_approval.is_none());
        assert!(app.state.bots.iter().any(|b| b.handle == "@helper"));
    }

    #[test]
    fn provider_key_save_does_not_leak_turn_tokens_and_sidebar_delete_confirms() {
        let (mut app, _rx) = live_app_two_bots();
        app.provider_auth_prompt = Some(ProviderAuthPrompt {
            provider: quel_core::CloudProviderId::OpenRouter,
            masked_input: "sk-or-test".into(),
            secondary_input: String::new(),
            editing_secondary: false,
            headless_pkce_verifier: None,
            status_line: String::new(),
        });
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(
            app.active_turn_tokens.is_empty(),
            "ValidateAndSaveProviderKey must not allocate a turn token"
        );

        // Sidebar 'x' on a bot must prompt destructive confirmation rather than deleting immediately
        app.focus = FocusPane::Sidebar;
        let nodes = app.sidebar_nodes();
        let bot_idx = nodes
            .iter()
            .position(|n| matches!(n, SidebarNode::Bot { handle, .. } if handle == "@bot1"))
            .unwrap();
        app.sidebar_cursor = bot_idx;
        let count_before = app.state.bots.len();
        app.handle_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));
        assert_eq!(app.state.bots.len(), count_before);
        assert_eq!(
            app.pending_destructive_command.as_deref(),
            Some("/delete-bot @bot1")
        );

        // Confirming 'y' deletes bot & cleans up active_bot and caches
        app.active_bot = Some("@bot1".into());
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        assert!(!app.state.bots.iter().any(|b| b.handle == "@bot1"));
        assert_ne!(app.active_bot.as_deref(), Some("@bot1"));
    }

    #[test]
    fn sequential_bot_queue_isolates_threads_and_clears_on_cancel_and_cjk_wrap_uses_display_width()
    {
        let (mut app, _rx) = live_app_two_bots();
        app.sequential_bot_queue
            .push_back(("direct:@bot1".into(), "@bot2".into(), "task1".into()));
        app.sequential_bot_queue
            .push_back(("direct:@bot2".into(), "@bot1".into(), "task2".into()));
        start_run(&mut app, "direct:@bot1");
        app.cancel_thread_turn("direct:@bot1");
        assert_eq!(app.sequential_bot_queue.len(), 1);
        assert_eq!(app.sequential_bot_queue[0].0, "direct:@bot2");

        // CJK double-width characters (5 chars = 10 display columns) must wrap at width 6 into 2 lines
        let lines = vec![ratatui::text::Line::from("你好世界啊")];
        assert_eq!(crate::ui::word_wrapped_line_count(&lines, 6), 2);

        // Markdown render cache populates on completed messages and reuses across frames
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let mut demo = App::new_demo();
        demo.open_direct_chat("@builder");
        demo.push_message_to_thread(
            "direct:@builder",
            placeholder("@builder", "**Cached** markdown body"),
        );
        let mut term = Terminal::new(TestBackend::new(100, 30)).unwrap();
        term.draw(|f| crate::ui::render(f, &demo)).unwrap();
        assert!(!demo.markdown_render_cache.borrow().is_empty());
    }

    #[test]
    fn warden_egress_blocked_inline_card_allows_once_persists_workspace_and_retries() {
        let dir = std::env::temp_dir().join(format!("quel-warden-egress-{}", uuid_like()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = QuelStore::open(dir.join("test.db")).unwrap();

        let (mut app, mut rx) = live_app_two_bots();
        app.store = Some(store);
        app.state.bots[0].worktree = dir.to_string_lossy().into_owned();
        app.open_direct_chat("@bot1");
        app.active_provider = "opencode".into();
        app.send_chat_message("hello world".into());

        let first = rx.try_recv().expect("initial ChatTurn dispatched");
        let turn_id = match first {
            BackendDispatch::ChatTurn { turn_id, .. } => turn_id,
            other => panic!("expected ChatTurn, got {other:?}"),
        };

        // Warden blocks an egress host, then the turn fails — card must remain visible
        app.record_warden_egress_blocked(turn_id, "direct:@bot1", "api.blocked-vendor.io".into());
        app.fail_thread_turn_for_turn(turn_id, "direct:@bot1", "connection refused");
        assert!(matches!(
            app.pending_action_approval.as_ref().map(|c| &c.kind),
            Some(PendingActionKind::WardenEgressBlocked { host, .. }) if host == "api.blocked-vendor.io"
        ));

        // Typing '1' in a non-empty Composer must NOT hijack the card
        app.focus = FocusPane::Composer;
        app.clear_composer();
        app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE));
        assert!(app.pending_action_approval.is_some());
        assert_eq!(app.composer_text(), "a1");
        app.clear_composer();

        // Focusing Main and pressing '1' allows once & retries with host in warden_policy
        app.focus = FocusPane::Main;
        app.handle_key(KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE));
        assert!(app.pending_action_approval.is_none());
        let retry1 = rx.try_recv().expect("allow-once retry ChatTurn dispatched");
        let retry_turn_id = match retry1 {
            BackendDispatch::ChatTurn {
                turn_id,
                warden_policy,
                ..
            } => {
                assert!(
                    warden_policy
                        .allow_hosts
                        .contains(&"api.blocked-vendor.io".to_string())
                );
                turn_id
            }
            other => panic!("expected retry ChatTurn, got {other:?}"),
        };

        // Pressing '2' cancels the still-running turn, persists the host in SQLite kv_settings, and retries
        app.record_warden_egress_blocked(
            retry_turn_id,
            "direct:@bot1",
            "api.persisted-vendor.io".into(),
        );
        app.focus = FocusPane::Main;
        app.handle_key(KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE));
        let cancel_msg = rx.try_recv().expect("CancelTurn dispatched before retry");
        assert!(matches!(cancel_msg, BackendDispatch::CancelTurn { .. }));
        let retry2 = rx
            .try_recv()
            .expect("workspace-allow retry ChatTurn dispatched");
        match retry2 {
            BackendDispatch::ChatTurn { warden_policy, .. } => {
                assert!(
                    warden_policy
                        .allow_hosts
                        .contains(&"api.persisted-vendor.io".to_string())
                );
            }
            other => panic!("expected retry ChatTurn, got {other:?}"),
        }
        let persisted = load_workspace_warden_allow_hosts(
            app.store.as_ref().unwrap(),
            &dir.to_string_lossy(),
            "opencode",
        );
        assert_eq!(persisted, vec!["api.persisted-vendor.io".to_string()]);

        // Pressing '3' dismisses card without dispatching a retry
        let latest_id = app.latest_turn_id_for_thread("direct:@bot1").unwrap_or(0);
        app.record_warden_egress_blocked(latest_id, "direct:@bot1", "evil.example.com".into());
        app.focus = FocusPane::Main;
        app.handle_key(KeyEvent::new(KeyCode::Char('3'), KeyModifiers::NONE));
        assert!(app.pending_action_approval.is_none());
        assert!(rx.try_recv().is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn captured_question_tool_card_renders_and_answers_via_quick_key() {
        let (mut app, mut rx) = live_app_two_bots();
        app.open_direct_chat("@bot1");
        app.send_chat_message("help me configure Axiom".into());
        let first = rx.try_recv().expect("initial turn");
        let turn_id = match first {
            BackendDispatch::ChatTurn { turn_id, .. } => turn_id,
            other => panic!("expected ChatTurn, got {other:?}"),
        };

        app.record_turn_ask_card(
            turn_id,
            "direct:@bot1",
            AskQuestionCard {
                id: "q1".into(),
                prompt: "Which desktop profile?".into(),
                options: vec!["Minimal ISO".into(), "Full Desktop".into()],
                selected: 0,
                answered: None,
            },
        );
        app.finish_stream_turn_for_turn(
            turn_id,
            "direct:@bot1",
            "Which desktop profile?".into(),
            "opencode/default",
        );

        let msgs = app.thread_messages_cache.get("direct:@bot1").unwrap();
        assert!(msgs.last().unwrap().ask_card.is_some());

        // Focus Main and press '2' -> answers the card and dispatches "Full Desktop"
        app.focus = FocusPane::Main;
        app.handle_key(KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE));
        let followup = rx.try_recv().expect("follow-up ChatTurn dispatched");
        match followup {
            BackendDispatch::ChatTurn { user_prompt, .. } => {
                assert!(user_prompt.contains("Full Desktop"));
            }
            other => panic!("expected follow-up ChatTurn, got {other:?}"),
        }
    }

    #[test]
    fn sandbox_command_toggles_dev_strict_persists_and_egress_queue_preserves_multiple_hosts() {
        let dir = std::env::temp_dir().join(format!("quel-sandbox-cmd-{}", uuid_like()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = QuelStore::open(dir.join("test.db")).unwrap();

        let (mut app, _rx) = live_app_two_bots();
        app.store = Some(store);
        assert_eq!(app.sandbox_network_mode, SandboxNetworkMode::Dev);

        // /sandbox strict persists to kv_settings
        app.execute_slash_command("/sandbox strict");
        assert_eq!(app.sandbox_network_mode, SandboxNetworkMode::Strict);
        assert_eq!(
            load_sandbox_network_mode(app.store.as_ref().unwrap()),
            SandboxNetworkMode::Strict
        );

        // /sandbox dev persists back to Dev
        app.execute_slash_command("/sandbox dev");
        assert_eq!(app.sandbox_network_mode, SandboxNetworkMode::Dev);
        assert_eq!(
            load_sandbox_network_mode(app.store.as_ref().unwrap()),
            SandboxNetworkMode::Dev
        );

        // Multiple egress blocks queue instead of overwriting the first card
        app.open_direct_chat("@bot1");
        app.record_warden_egress_blocked(1, "direct:@bot1", "first.example.com".into());
        app.record_warden_egress_blocked(1, "direct:@bot1", "second.example.com".into());
        assert_eq!(app.pending_egress_queue.len(), 1);
        assert!(matches!(
            app.pending_action_approval.as_ref().map(|c| &c.kind),
            Some(PendingActionKind::WardenEgressBlocked { host, .. }) if host == "first.example.com"
        ));

        app.focus = FocusPane::Main;
        app.handle_key(KeyEvent::new(KeyCode::Char('3'), KeyModifiers::NONE));
        assert!(app.pending_egress_queue.is_empty());
        assert!(matches!(
            app.pending_action_approval.as_ref().map(|c| &c.kind),
            Some(PendingActionKind::WardenEgressBlocked { host, .. }) if host == "second.example.com"
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn utility_slash_command_opens_modal_and_esc_restores_chat_composer_and_thread() {
        let mut app = App::new_demo();
        app.state.screen = Screen::DirectChat {
            bot_handle: "@builder".into(),
        };
        app.composer_lines = vec!["draft message".into()];
        app.composer_row = 0;
        app.main_scroll = 7;
        app.auto_follow = false;

        app.execute_slash_command("/skills");
        assert_eq!(app.active_modal, Some(Screen::Skills));
        assert_eq!(
            app.state.screen,
            Screen::DirectChat {
                bot_handle: "@builder".into()
            }
        );
        assert_eq!(app.focus, FocusPane::Main);

        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.active_modal, None);
        assert_eq!(app.focus, FocusPane::Composer);
        assert_eq!(app.composer_text(), "draft message");
        assert_eq!(app.main_scroll, 7);
        assert_eq!(
            app.state.screen,
            Screen::DirectChat {
                bot_handle: "@builder".into()
            }
        );
    }

    #[test]
    fn ctrl_k_palette_filters_to_plugins_opens_modal_and_esc_returns_to_chat() {
        let mut app = App::new_demo();
        app.state.screen = Screen::TeamChat;
        app.focus = FocusPane::Composer;

        app.handle_key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::CONTROL));
        assert!(app.command_palette_open);
        assert!(app.command_palette_query.is_empty());
        assert_eq!(app.command_palette_selected, 0);

        for ch in "plug".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        let filtered = app.filtered_command_palette_items();
        assert!(
            filtered
                .first()
                .is_some_and(|item| item.label.contains("Plugins")),
            "expected Plugins first, got {:?}",
            filtered.iter().map(|i| &i.label).collect::<Vec<_>>()
        );

        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(!app.command_palette_open);
        assert_eq!(app.active_modal, Some(Screen::Plugins));
        assert_eq!(app.state.screen, Screen::TeamChat);

        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.active_modal, None);
        assert_eq!(app.state.screen, Screen::TeamChat);
        assert_eq!(app.focus, FocusPane::Composer);
    }

    #[test]
    fn command_palette_empty_filter_keeps_palette_open_and_enter_is_noop() {
        let mut app = App::new_demo();
        app.state.screen = Screen::TeamChat;
        app.handle_key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::CONTROL));
        for ch in "zzzz".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        assert!(app.filtered_command_palette_items().is_empty());

        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.command_palette_open);
        assert_eq!(app.active_modal, None);
        assert_eq!(app.state.screen, Screen::TeamChat);
    }

    #[test]
    fn command_palette_up_down_selection_stays_in_bounds() {
        let mut app = App::new_demo();
        app.handle_key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::CONTROL));
        let len = app.filtered_command_palette_items().len();
        assert!(len > 1);

        app.handle_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        assert_eq!(app.command_palette_selected, 0);

        for _ in 0..(len + 5) {
            app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        }
        assert_eq!(app.command_palette_selected, len - 1);

        for _ in 0..(len + 5) {
            app.handle_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        }
        assert_eq!(app.command_palette_selected, 0);
    }

    #[test]
    fn command_palette_esc_closes_palette_without_changing_active_modal() {
        let mut app = App::new_demo();
        app.state.screen = Screen::TeamChat;
        app.open_modal(Screen::Skills);
        app.handle_key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::CONTROL));
        assert!(app.command_palette_open);

        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(!app.command_palette_open);
        assert_eq!(app.active_modal, Some(Screen::Skills));
        assert_eq!(app.state.screen, Screen::TeamChat);
    }

    #[test]
    fn native_provider_configured_detects_keychain_openai_and_anthropic_keys() {
        let mut app = App::new_demo();
        app.native_keychain_providers.insert("openai".into());
        assert!(app.native_provider_configured("openai"));
        assert!(!app.native_provider_configured("anthropic"));

        app.native_keychain_providers.clear();
        app.native_keychain_providers.insert("anthropic".into());
        assert!(app.native_provider_configured("anthropic"));
        assert!(!app.native_provider_configured("openai"));
    }

    #[test]
    fn custom_provider_appears_in_providers_and_can_be_selected_as_active_bot_provider() {
        let registry = quel_core::CustomRegistry {
            providers: vec![quel_core::CustomProviderConfig {
                id: "lmstudio".into(),
                name: "LM Studio".into(),
                api_format: quel_core::CustomApiFormat::OpenAiCompat,
                base_url: "http://127.0.0.1:1234/v1".into(),
                api_key_env: None,
                default_model: Some("local-llama".into()),
                models: vec!["local-llama".into()],
                models_endpoint: None,
            }],
            agents: vec![],
            warnings: vec![],
        };
        let providers = quel_core::build_live_providers_with_registry(&[], &registry);
        assert!(
            providers.iter().any(|p| p.name == "lmstudio"),
            "custom provider must appear in /providers: {providers:?}"
        );

        let mut app = App::new_demo();
        app.state.screen = Screen::TeamChat;
        app.open_modal(Screen::Providers);
        app.state.providers = providers;
        app.active_provider = "claude".into();
        app.active_model = "claude-sonnet-4-6".into();
        app.list_cursor = app
            .state
            .providers
            .iter()
            .position(|p| p.name == "lmstudio")
            .expect("lmstudio entry");
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.active_provider, "lmstudio");
        assert_eq!(app.active_model, "local-llama");

        // Structured sync warnings are stored per provider and shown in the modal state.
        app.update_synced_models_report(
            "lmstudio".into(),
            vec!["local-llama".into()],
            Some("remote API: HTTP 401 Unauthorized (check API key)".into()),
            "remote=0 static=1".into(),
        );
        assert!(
            app.model_sync_warnings
                .get("lmstudio")
                .is_some_and(|w| w.contains("HTTP 401"))
        );
    }

    #[test]
    fn stale_model_sync_result_does_not_overwrite_newer_result() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut app = App::new_demo();
        app.dispatch_tx = Some(tx);
        app.request_model_sync("openai");
        app.request_model_sync("openai");
        let (old_id, new_id) = match (rx.try_recv().unwrap(), rx.try_recv().unwrap()) {
            (
                BackendDispatch::SyncModels {
                    provider: old_provider,
                    request_id: old_id,
                },
                BackendDispatch::SyncModels {
                    provider: new_provider,
                    request_id: new_id,
                },
            ) => {
                assert_eq!(old_provider, "openai");
                assert_eq!(new_provider, "openai");
                (old_id, new_id)
            }
            other => panic!("expected two SyncModels dispatches, got {other:?}"),
        };
        assert!(
            new_id > old_id,
            "later sync must have a higher request number"
        );

        // The newer fast sync finishes first.
        assert!(app.apply_synced_models_report(
            "openai".into(),
            new_id,
            vec!["new-model".into()],
            None,
            "new summary".into(),
        ));
        assert_eq!(
            app.synced_models.get("openai"),
            Some(&vec!["new-model".to_string()])
        );

        // The older slow sync finishes later and must be ignored.
        assert!(!app.apply_synced_models_report(
            "openai".into(),
            old_id,
            vec!["old-model".into()],
            Some("old warning".into()),
            "old summary".into(),
        ));
        assert_eq!(
            app.synced_models.get("openai"),
            Some(&vec!["new-model".to_string()])
        );
        assert_eq!(
            app.model_sync_summaries.get("openai").map(String::as_str),
            Some("new summary")
        );
        assert!(!app.model_sync_warnings.contains_key("openai"));

        // An even newer result is still accepted.
        assert!(app.apply_synced_models_report(
            "openai".into(),
            new_id + 1,
            vec!["newer-model".into()],
            None,
            "newer summary".into(),
        ));
        assert_eq!(
            app.synced_models.get("openai"),
            Some(&vec!["newer-model".to_string()])
        );
    }

    fn uuid_like() -> String {
        format!(
            "{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        )
    }
}
