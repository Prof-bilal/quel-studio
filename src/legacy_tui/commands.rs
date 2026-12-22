use super::*;

/// Slash commands that open a utility screen as a modal over the chat canvas.
const MODAL_SLASH_COMMANDS: &[&str] = &[
    "/board",
    "/kanban",
    "/vault",
    "/docs",
    "/plugins",
    "/mcp",
    "/skills",
    "/connect",
    "/box",
    "/remote",
    "/lessons",
    "/agent-tube",
    "/qlesson",
    "/workflows",
    "/loops",
    "/dev-studio",
    "/studio",
    "/providers",
    "/models",
    "/settings",
    "/config",
];

impl App {
    pub fn active_popup_options(&self) -> Vec<PopupOption> {
        let active_line = self
            .composer_lines
            .get(self.composer_row)
            .map(|s| s.as_str())
            .unwrap_or("");
        let last_tok = active_line.split_whitespace().last().unwrap_or("");
        match self.popup_kind {
            ComposerPopupKind::Slash => self
                .filtered_slash_commands()
                .into_iter()
                .map(|c| PopupOption {
                    value: c.name.to_string(),
                    hint: format!("{} {}", c.args_hint, c.description),
                })
                .collect(),
            ComposerPopupKind::AtTrigger => {
                let needle = last_tok.trim_start_matches('@').to_lowercase();
                let mut items = vec![
                    PopupOption {
                        value: "@provider".into(),
                        hint: format!("Switch AI provider (current: {})", self.active_provider),
                    },
                    PopupOption {
                        value: "@model".into(),
                        hint: format!("Switch model (current: {})", self.active_model),
                    },
                    PopupOption {
                        value: "@effort".into(),
                        hint: format!("Switch reasoning effort (current: {})", self.active_effort),
                    },
                ];
                for bot in &self.state.bots {
                    items.push(PopupOption {
                        value: bot.handle.clone(),
                        hint: format!("Mention bot ({})", bot.runtime),
                    });
                }
                items
                    .into_iter()
                    .filter(|i| {
                        needle.is_empty()
                            || i.value
                                .trim_start_matches('@')
                                .to_lowercase()
                                .contains(&needle)
                    })
                    .collect()
            }
            ComposerPopupKind::Skill => {
                let needle = last_tok.trim_start_matches('$').to_lowercase();
                self.state
                    .skills
                    .iter()
                    .filter(|s| {
                        needle.is_empty()
                            || s.name.to_lowercase().contains(&needle)
                            || s.description.to_lowercase().contains(&needle)
                    })
                    .take(12)
                    .map(|s| PopupOption {
                        value: format!("${}", s.name),
                        hint: s.description.clone(),
                    })
                    .collect()
            }
            ComposerPopupKind::Provider => {
                let mut items: Vec<PopupOption> = self
                    .state
                    .providers
                    .iter()
                    .map(|p| PopupOption {
                        value: p.name.clone(),
                        hint: format!("{} · {}", p.storage, p.default_model),
                    })
                    .collect();
                if items.is_empty() {
                    for p in [
                        "claude", "codex", "gemini", "devin", "kiro", "agy", "opencode", "ollama",
                    ] {
                        items.push(PopupOption {
                            value: p.into(),
                            hint: "Provider".into(),
                        });
                    }
                }
                items
            }
            ComposerPopupKind::Model => {
                let (list, is_live) = self.all_models_for_active_provider();
                let query = self.model_popup_query().unwrap_or_default();
                let tokens: Vec<String> =
                    query.split_whitespace().map(|t| t.to_lowercase()).collect();
                list.into_iter()
                    .filter(|m| {
                        if tokens.is_empty() {
                            true
                        } else {
                            let lower = m.to_lowercase();
                            tokens.iter().all(|tok| lower.contains(tok))
                        }
                    })
                    .map(|m| PopupOption {
                        value: m,
                        hint: if is_live {
                            format!("{} (live synced)", self.active_provider)
                        } else {
                            format!("{} (syncing...)", self.active_provider)
                        },
                    })
                    .collect()
            }
            ComposerPopupKind::Effort => ["low", "medium", "high", "max"]
                .into_iter()
                .map(|e| PopupOption {
                    value: e.to_string(),
                    hint: match e {
                        "low" => "Fastest, minimal reasoning".into(),
                        "medium" => "Balanced speed & depth".into(),
                        "high" => "Deep reasoning & verification".into(),
                        _ => "Maximum thoroughness".into(),
                    },
                })
                .collect(),
        }
    }

    fn all_models_for_active_provider(&self) -> (Vec<String>, bool) {
        let key = canonical_provider_key(&self.active_provider);
        match self.synced_models.get(&key) {
            Some(v) if !v.is_empty() => (v.clone(), true),
            _ => (
                models_for_provider(&self.active_provider)
                    .into_iter()
                    .map(|s| s.to_string())
                    .collect(),
                false,
            ),
        }
    }

    /// Extract the live search filter after `@model` in the active composer line
    /// (e.g., `@model flash` -> `Some("flash")`, `@model` -> `Some("")`).
    pub fn model_popup_query(&self) -> Option<String> {
        let line = self.composer_lines.get(self.composer_row)?;
        let lower = line.to_ascii_lowercase();
        let idx = lower.rfind("@model")?;
        // Ensure `@model` starts at line start or after whitespace
        if idx > 0 && !line[..idx].chars().last().is_some_and(char::is_whitespace) {
            return None;
        }
        let rest = &line[idx + "@model".len()..];
        if rest.is_empty() {
            return Some(String::new());
        }
        if rest.starts_with(char::is_whitespace) {
            return Some(rest.trim_start().to_string());
        }
        None
    }

    /// Return `(matching_count, total_count)` for the active provider's model picker.
    pub fn model_popup_counts(&self) -> (usize, usize) {
        let (all, _) = self.all_models_for_active_provider();
        let total = all.len();
        let query = self.model_popup_query().unwrap_or_default();
        let tokens: Vec<String> = query.split_whitespace().map(|t| t.to_lowercase()).collect();
        if tokens.is_empty() {
            return (total, total);
        }
        let matched = all
            .iter()
            .filter(|m| {
                let lower = m.to_lowercase();
                tokens.iter().all(|tok| lower.contains(tok))
            })
            .count();
        (matched, total)
    }

    pub fn filtered_slash_commands(&self) -> Vec<&'static SlashCommand> {
        let text = self.composer_text();
        let first_token = text.split_whitespace().next().unwrap_or("");
        filter_commands(first_token)
    }

    pub(super) fn apply_inline_popup_selection(&mut self, value: String) {
        let kind = self.popup_kind;
        self.slash_popup_open = false;
        self.slash_selected = 0;

        if kind == ComposerPopupKind::AtTrigger {
            match value.as_str() {
                "@provider" => {
                    self.popup_kind = ComposerPopupKind::Provider;
                    self.slash_popup_open = true;
                    return;
                }
                "@model" => {
                    if let Some(line) = self.composer_lines.get_mut(self.composer_row) {
                        if truncate_after_last_whitespace(line) {
                            line.push_str("@model ");
                        } else {
                            *line = "@model ".to_string();
                        }
                    }
                    self.request_model_sync(&self.active_provider.clone());
                    self.popup_kind = ComposerPopupKind::Model;
                    self.slash_popup_open = true;
                    return;
                }
                "@effort" => {
                    self.popup_kind = ComposerPopupKind::Effort;
                    self.slash_popup_open = true;
                    return;
                }
                _ => {
                    // Bot @selection: if standalone on single line (non-shared), switch active bot + sync brain;
                    // otherwise keep `@bot ` inline in the prompt (start, middle, or end of any line)
                    let is_shared =
                        self.active_thread_idx > 0 || matches!(self.state.screen, Screen::TeamChat);
                    let is_single_line = self.composer_lines.len() <= 1;
                    if let Some(line) = self.composer_lines.get_mut(self.composer_row) {
                        if truncate_after_last_whitespace(line) {
                            line.push_str(&format!("{value} "));
                            self.state.status_toast = Some(format!("Mentioned {value} in prompt"));
                            return;
                        } else if !is_single_line || is_shared {
                            line.clear();
                            line.push_str(&format!("{value} "));
                            self.state.status_toast = Some(format!("Mentioned {value} in prompt"));
                            return;
                        } else {
                            // Standalone `@bot` switch -> clear input and sync brain
                            line.clear();
                        }
                    }
                    self.sync_active_brain_from_bot(&value);
                    self.state.status_toast = Some(format!(
                        "Active bot -> {value} ({}/{})",
                        self.active_provider, self.active_model
                    ));
                    return;
                }
            }
        }

        if let Some(line) = self.composer_lines.get_mut(self.composer_row) {
            if kind == ComposerPopupKind::Model {
                let lower = line.to_ascii_lowercase();
                if let Some(idx) = lower.rfind("@model") {
                    line.truncate(idx);
                } else if !truncate_after_last_whitespace(line) {
                    line.clear();
                }
            } else if !truncate_after_last_whitespace(line) {
                line.clear();
            }
            if kind == ComposerPopupKind::Skill {
                line.push_str(&format!("{value} "));
                self.state.status_toast = Some(format!("Attached skill {value} to prompt"));
                return;
            }
        }

        match kind {
            ComposerPopupKind::Provider => {
                let key = canonical_provider_key(&value);
                self.active_provider = value.clone();
                self.active_model = self
                    .synced_models
                    .get(&key)
                    .and_then(|v| v.first().cloned())
                    .unwrap_or_else(|| default_model_for_provider(&value).to_string());
                self.persist_active_brain_to_bot();
                self.request_model_sync(&value);
                self.state.status_toast = Some(format!(
                    "Switched provider -> {} ({}) · saved",
                    self.active_provider, self.active_model
                ));
            }
            ComposerPopupKind::Model => {
                self.active_model = value.clone();
                self.persist_active_brain_to_bot();
                self.state.status_toast = Some(format!("Switched model -> {value} · saved"));
            }
            ComposerPopupKind::Effort => {
                self.active_effort = value.clone();
                self.persist_active_brain_to_bot();
                self.state.status_toast = Some(format!("Switched effort -> {value} · saved"));
            }
            _ => {}
        }
    }

    pub fn request_model_sync(&mut self, provider: &str) {
        let request_id = next_model_sync_request_id();
        if let Some(tx) = &self.dispatch_tx {
            let _ = tx.send(BackendDispatch::SyncModels {
                provider: canonical_provider_key(provider),
                request_id,
            });
        }
    }

    pub fn sync_all_detected_providers(&mut self) {
        let mut providers = Vec::new();
        for p in &self.state.providers {
            let key = canonical_provider_key(&p.name);
            if !providers.contains(&key) {
                providers.push(key);
            }
        }
        let active_key = canonical_provider_key(&self.active_provider);
        if !providers.contains(&active_key) {
            providers.push(active_key);
        }
        let requests: Vec<(String, u64)> = providers
            .into_iter()
            .map(|provider| (provider, next_model_sync_request_id()))
            .collect();
        if let Some(tx) = &self.dispatch_tx {
            let _ = tx.send(BackendDispatch::SyncAllModels { requests });
        }
    }

    /// Apply a model-sync report only if it is at least as new as the last applied report
    /// for this provider. Older slow replies must not overwrite newer fast replies.
    pub fn apply_synced_models_report(
        &mut self,
        provider: String,
        request_id: u64,
        models: Vec<String>,
        warning: Option<String>,
        source_summary: String,
    ) -> bool {
        let key = canonical_provider_key(&provider);
        let latest = self.model_sync_last_applied.entry(key).or_insert(0);
        if request_id < *latest {
            return false;
        }
        *latest = request_id;
        self.update_synced_models_report(provider, models, warning, source_summary);
        true
    }

    /// Apply a structured model-sync report: live models, warning, and source counts.
    pub fn update_synced_models_report(
        &mut self,
        provider: String,
        mut models: Vec<String>,
        warning: Option<String>,
        source_summary: String,
    ) {
        let key = canonical_provider_key(&provider);
        let mut dedup = Vec::new();
        for model in models.drain(..) {
            let m = model.trim();
            if !m.is_empty() && !dedup.iter().any(|x| x == m) {
                dedup.push(m.to_string());
            }
        }
        models = dedup;
        match &warning {
            Some(w) if !w.trim().is_empty() => {
                self.model_sync_warnings.insert(key.clone(), w.clone());
            }
            _ => {
                self.model_sync_warnings.remove(&key);
            }
        }
        if !source_summary.trim().is_empty() {
            self.model_sync_summaries
                .insert(key.clone(), source_summary);
        }
        self.update_synced_models(provider, models);
    }

    /// Update the live synced-models cache ONLY — never overwrite a bot's non-empty saved model.
    pub fn update_synced_models(&mut self, provider: String, models: Vec<String>) {
        if !models.is_empty() {
            let key = canonical_provider_key(&provider);
            if key == canonical_provider_key(&self.active_provider)
                && self.active_model.trim().is_empty()
            {
                self.active_model = models[0].clone();
            }
            for p in &mut self.state.providers {
                if canonical_provider_key(&p.name) == key {
                    p.default_model = models[0].clone();
                }
            }
            self.synced_models.insert(key, models);
        }
    }

    pub(super) fn sync_slash_popup(&mut self) {
        self.slash_explicitly_selected = false;
        let text = self.composer_text();
        let active_line = self
            .composer_lines
            .get(self.composer_row)
            .map(|s| s.as_str())
            .unwrap_or("");
        let last_tok = active_line.split_whitespace().last().unwrap_or("");
        let trailing_space = active_line.ends_with(char::is_whitespace);

        if text.starts_with('/') && !text.contains('\n') && !text.contains(' ') {
            self.popup_kind = ComposerPopupKind::Slash;
            self.slash_popup_open = true;
        } else if text.starts_with('/') && text.contains(' ') {
            // Once a slash command has arguments (e.g. `/imagegen ...` or `/chat @bot`), never trap Enter in an inline popup
            self.slash_popup_open = false;
            return;
        } else if !trailing_space && last_tok.starts_with('$') {
            self.popup_kind = ComposerPopupKind::Skill;
            self.slash_popup_open = true;
        } else if !trailing_space && last_tok.eq_ignore_ascii_case("@provider") {
            self.popup_kind = ComposerPopupKind::Provider;
            self.slash_popup_open = true;
        } else if self.model_popup_query().is_some() {
            if self.popup_kind != ComposerPopupKind::Model || !self.slash_popup_open {
                self.request_model_sync(&self.active_provider.clone());
            }
            self.popup_kind = ComposerPopupKind::Model;
            self.slash_popup_open = true;
        } else if !trailing_space
            && (last_tok.eq_ignore_ascii_case("@effort") || last_tok.eq_ignore_ascii_case("@effor"))
        {
            self.popup_kind = ComposerPopupKind::Effort;
            self.slash_popup_open = true;
        } else if !trailing_space && last_tok.starts_with('@') {
            self.popup_kind = ComposerPopupKind::AtTrigger;
            self.slash_popup_open = true;
        } else {
            self.slash_popup_open = false;
            return;
        }

        let count = self.active_popup_options().len();
        if count == 0 {
            if matches!(
                self.popup_kind,
                ComposerPopupKind::AtTrigger | ComposerPopupKind::Skill
            ) {
                self.slash_popup_open = false;
            }
            self.slash_selected = 0;
        } else if self.slash_selected >= count {
            self.slash_selected = count - 1;
        }
    }

    /// Execute a slash command. Returns `true` when the command pre-filled the composer
    /// with a template that the caller must preserve instead of clearing.
    pub fn execute_slash_command(&mut self, raw: &str) -> bool {
        let trimmed = raw.trim();
        let cmd = trimmed
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_lowercase();
        if quel_core::find_command_exact(&cmd).is_some_and(|c| c.destructive) {
            self.pending_destructive_command = Some(trimmed.to_string());
            self.state.status_toast = Some(format!("Confirm destructive command `{cmd}`? [y/N]"));
            return false;
        }
        self.execute_confirmed_slash_command(trimmed)
    }

    /// Execute a confirmed slash command. Returns `true` when the composer was intentionally
    /// pre-filled with a command template and should not be cleared by the caller.
    pub fn execute_confirmed_slash_command(&mut self, raw: &str) -> bool {
        let trimmed = raw.trim();
        let mut parts = trimmed.split_whitespace();
        let cmd = parts.next().unwrap_or("").to_lowercase();
        let arg = parts.next();

        // Utility screens open as modals over chat: keep the chat scroll position intact.
        if !MODAL_SLASH_COMMANDS.contains(&cmd.as_str()) {
            self.main_scroll = 0;
            self.auto_follow = true;
        }
        self.list_cursor = 0;
        let mut keep_composer = false;

        match cmd.as_str() {
            "/create-bot" | "/new" | "/bot" => {
                self.open_wizard(arg);
                self.state.status_toast = Some("Launched interactive /create-bot wizard".into());
            }
            "/spawn" => {
                let role_arg = arg.unwrap_or("").trim();
                let rest: Vec<&str> = parts.collect();
                let task = rest.join(" ").trim().to_string();
                if role_arg.is_empty() {
                    self.state.status_toast = Some(
                        "Usage: /spawn <role> <task> (e.g. /spawn reviewer audit src/)".into(),
                    );
                } else {
                    let bot = self.quick_spawn_specialist_bot(role_arg, None);
                    let handle = bot.handle.clone();
                    if task.is_empty() {
                        self.state.status_toast = Some(format!(
                            "Spawned {} {handle} ({})",
                            bot.resolved_avatar(),
                            bot.role.label()
                        ));
                    } else {
                        self.send_chat_message(format!("{handle} {task}"));
                    }
                }
            }
            "/delete-bot" | "/delete" | "/rm" | "/remove-bot" => {
                let target = arg
                    .map(|s| s.to_string())
                    .or_else(|| match &self.state.screen {
                        Screen::DirectChat { bot_handle } => Some(bot_handle.clone()),
                        _ => None,
                    });
                if let Some(h) = target {
                    self.delete_bot_by_handle(&h);
                } else {
                    self.state.status_toast =
                        Some("Usage: /delete-bot @handle (or press x on a bot in Sidebar)".into());
                }
            }
            "/clear" => {
                self.clear_active_chat_messages();
                self.state.status_toast = Some("Cleared current chat messages".into());
            }
            "/reset" => {
                if let Some(tid) = self.focused_thread_id()
                    && self.has_running_turn_in_thread(&tid)
                {
                    self.cancel_thread_turn(&tid);
                }
                self.clear_active_chat_messages();
                self.state.status_toast = Some("Reset current session".into());
            }
            "/chat" | "/dm" => {
                self.active_modal = None;
                let handle = arg
                    .map(|a| {
                        if a.starts_with('@') {
                            a.to_string()
                        } else {
                            format!("@{a}")
                        }
                    })
                    .or_else(|| self.state.bots.first().map(|b| b.handle.clone()))
                    .unwrap_or_else(|| "@assistant".to_string());
                self.open_direct_chat(&handle);
                self.state.status_toast = Some(format!(
                    "Direct 1-on-1 chat with {handle} ({}/{})",
                    self.active_provider, self.active_model
                ));
            }
            "/thread" | "/threads" => {
                let sub = arg.map(|s| s.to_lowercase());
                let rest: Vec<&str> = parts.collect();
                let tail = rest.join(" ");
                match sub.as_deref() {
                    Some("new") | Some("create") | Some("branch") => {
                        let title = if tail.trim().is_empty() {
                            None
                        } else {
                            Some(tail.as_str())
                        };
                        self.create_workspace_thread(title);
                    }
                    Some("switch") | Some("go") | Some("select") => {
                        if tail.trim().is_empty() {
                            self.thread_switcher_cursor = self.active_thread_idx;
                            self.thread_switcher_open = true;
                        } else {
                            self.switch_workspace_thread(&tail);
                        }
                    }
                    Some("rename") => {
                        self.rename_active_workspace_thread(&tail);
                    }
                    Some("list") | None => {
                        self.thread_switcher_cursor = self.active_thread_idx;
                        self.thread_switcher_open = true;
                        self.state.status_toast = Some(format!(
                            "Workspace threads ({}) · ↑↓ Enter to switch",
                            self.workspace_threads.len()
                        ));
                    }
                    Some(other) => {
                        self.switch_workspace_thread(other);
                    }
                }
            }
            "/team" | "/room" => {
                self.active_modal = None;
                self.state.screen = Screen::TeamChat;
                self.state.status_toast =
                    Some("Team Chat · Press y/n/d on Main pane to approve".into());
            }
            "/approve" | "/diff" => {
                self.state.screen = Screen::Approve;
                self.focus = FocusPane::Main;
                self.state.status_toast =
                    Some("Approval & Diff Inspector · y=Approve n=Reject".into());
            }
            "/pty" | "/term" | "/playground" => {
                if let Some(a) = arg {
                    if a.eq_ignore_ascii_case("freebuff") {
                        self.spawn_playground("freebuff", "freebuff", vec![]);
                    } else if a.eq_ignore_ascii_case("shell") || a.eq_ignore_ascii_case("sh") {
                        let sh = crate::pty_manager::PtyManager::default_shell();
                        self.spawn_playground("shell", &sh, vec![]);
                    } else if a.starts_with('@') {
                        self.state.screen = Screen::Pty {
                            bot_handle: a.to_string(),
                        };
                        self.focus = FocusPane::Main;
                        self.state.status_toast = Some(
                            "Live Agent PTY Pane · Space to switch session · /pty shell or /pty freebuff for background playground".into(),
                        );
                    } else {
                        let extra_args: Vec<String> = parts.map(str::to_string).collect();
                        self.spawn_playground(a, a, extra_args);
                    }
                } else if let Some(first) = self.pty_manager.session_by_index(0).map(str::to_string)
                {
                    self.focus_playground(&first);
                } else {
                    let sh = crate::pty_manager::PtyManager::default_shell();
                    self.spawn_playground("shell", &sh, vec![]);
                }
            }
            "/board" | "/kanban" => {
                self.open_modal(Screen::Board);
                self.state.status_toast = Some("Kanban Org Board · WIP leases active".into());
            }
            "/vault" | "/docs" => {
                self.open_modal(Screen::Vault);
                self.state.status_toast = Some("Docs Vault · RepoSpine semantic index".into());
            }
            "/plugins" | "/mcp" => {
                self.open_modal(Screen::Plugins);
                self.state.status_toast = Some("MCP Plugins · Space/Enter to toggle server".into());
            }
            "/skills" => {
                self.open_modal(Screen::Skills);
                self.state.status_toast =
                    Some("Multi-Select Skills · Space: check · a: all · n: /create-skill".into());
            }
            "/create-skill" | "/new-skill" => {
                self.skill_wizard = Some(CreateSkillWizard::new(arg));
                self.state.status_toast = Some("Opened 4-step /create-skill wizard".into());
            }
            "/schedule" | "/cron" | "/timer" => {
                let bot = arg;
                let rest: Vec<&str> = parts.collect();
                let when = if rest.is_empty() {
                    None
                } else {
                    Some(rest.join(" "))
                };
                self.schedule_wizard = Some(ScheduleWizard::new(bot, when.as_deref()));
                self.state.status_toast = Some("Opened Zero-RAM /schedule wizard".into());
            }
            "/connect" | "/box" | "/remote" => {
                self.connect.mcp_search_active = false;
                match arg.map(|s| s.to_lowercase()).as_deref() {
                    Some("higgsfield") => {
                        self.start_cloud_provider_auth(CloudProviderId::Higgsfield);
                        return false;
                    }
                    Some("vps") | Some("box") => self.connect.tab = ConnectTab::VpsQuelBox,
                    Some("mcp") | Some("market") => self.connect.tab = ConnectTab::McpMarketplace,
                    Some("colab") | Some("gpu") => self.connect.tab = ConnectTab::Colab,
                    _ => {}
                }
                self.open_modal(Screen::Connect);
                if let Some(tx) = &self.dispatch_tx {
                    let _ = tx.send(BackendDispatch::ProbeColab);
                    let _ = tx.send(BackendDispatch::DiscoverTailscale);
                }
                self.state.status_toast = Some(
                    "Unified /connect Wizard · [1] Colab · [2] VPS · [3] MCP Marketplace".into(),
                );
            }
            "/lessons" | "/agent-tube" | "/qlesson" => {
                self.open_modal(Screen::Lessons);
                self.state.status_toast = Some("AgentTube .qlesson Library (Phase 7)".into());
            }
            "/workflows" | "/loops" => {
                self.open_modal(Screen::Workflows);
                self.state.status_toast =
                    Some("Autonomous Objective Loops · Space to pause/resume".into());
            }
            "/market-yourself" | "/growth" => {
                self.state.screen = Screen::MarketYourself;
                self.focus = FocusPane::Main;
                self.state.status_toast =
                    Some("Market Yourself · Trend Radar + taste.rs + Buffer $0".into());
            }
            "/dev-studio" | "/studio" => {
                self.refresh_studio_assets();
                self.open_modal(Screen::DevStudio);
                if let Some(tx) = &self.dispatch_tx {
                    let _ = tx.send(BackendDispatch::ProbeCloudKeyStatuses);
                }
                self.state.status_toast = Some(format!(
                    "Dev Studio ({} assets) · [1]Brief [2]Bible [3]Storyboard [4]Render [5]Publish",
                    self.state.studio_assets.len()
                ));
            }
            "/watch-downloads" | "/watch" => {
                let enable = match arg.map(|s| s.to_lowercase()).as_deref() {
                    Some("on") | Some("start") | Some("true") => true,
                    Some("off") | Some("stop") | Some("false") => false,
                    _ => !self.watch_downloads_enabled,
                };
                self.set_watch_downloads(enable);
            }
            "/image" => {
                let mut idea_parts: Vec<&str> = Vec::new();
                if let Some(first) = arg {
                    idea_parts.push(first);
                }
                idea_parts.extend(parts);
                let raw_args = idea_parts.join(" ");
                let (req_arch, raw_idea) = parse_image_command_args(&raw_args);
                if raw_idea.trim().is_empty() {
                    self.focus = FocusPane::Composer;
                    self.composer_lines = vec!["/image --type auto ".into()];
                    self.composer_row = 0;
                    self.slash_popup_open = false;
                    keep_composer = true;
                    self.state.status_toast = Some(
                        "Usage: /image [--type auto|technical|informative|diagram|editorial|ui-mockup|photo] <prompt>".into(),
                    );
                } else {
                    if !matches!(
                        self.state.screen,
                        Screen::DirectChat { .. } | Screen::TeamChat
                    ) {
                        if let Some(bh) = self.resolved_active_bot() {
                            self.load_direct_history(&bh);
                            self.state.screen = Screen::DirectChat { bot_handle: bh };
                        } else {
                            self.state.screen = Screen::TeamChat;
                        }
                    }
                    self.active_modal = None;
                    let tid = match &self.state.screen {
                        Screen::DirectChat { bot_handle } => {
                            self.active_thread_key_for_bot(bot_handle)
                        }
                        _ => "team".into(),
                    };
                    let reference_images = self.reference_images_for_prompt(&tid, &raw_idea);
                    let image_provider = if is_svg_vector_request(&raw_idea) {
                        ImageGenProvider::LocalBrandSvg
                    } else {
                        self.studio_image_provider
                    };
                    let (resolved_arch, directed_prompt) = direct_image_prompt_with_refs(
                        &raw_idea,
                        req_arch,
                        !reference_images.is_empty(),
                    );
                    let aspect_ratio =
                        resolve_image_aspect_ratio(&raw_idea, req_arch).map(str::to_string);
                    self.record_composer_attachments_as_artifacts(&tid, &raw_idea);
                    let user_msg = ChatMessage {
                        sender: "You".into(),
                        handle: "@you".into(),
                        timestamp: "just now".into(),
                        body: format!("/image --type {} {raw_idea}", resolved_arch.label()),
                        thinking: None,
                        thinking_expanded: false,
                        tool_calls: Vec::new(),
                        duration_ms: None,
                        ask_card: None,
                        is_user: true,
                    };
                    self.push_message_to_thread(&tid, user_msg);
                    self.auto_follow = true;
                    if let Some(tx) = self.dispatch_tx.clone() {
                        self.last_dispatched_image_meta.insert(
                            tid.clone(),
                            (
                                directed_prompt.clone(),
                                resolved_arch.label().to_string(),
                                image_provider.label().to_string(),
                            ),
                        );
                        let (turn_id, cancel) = self.allocate_turn_token();
                        let out_dir = self.active_project_dir().join(".quel/media/images");
                        let cancel_for_run = cancel.clone();
                        let _ = tx.send(BackendDispatch::GenerateImage {
                            turn_id,
                            cancel,
                            thread_id: tid.clone(),
                            prompt: directed_prompt,
                            provider: image_provider,
                            out_dir,
                            reference_images,
                            aspect_ratio,
                        });
                        self.thread_runs.insert(
                            turn_id,
                            ThreadRunState::new(image_provider.label().into(), None, false)
                                .with_target(tid.clone(), "@studio", None)
                                .bind_turn(turn_id, cancel_for_run),
                        );
                        self.record_tool_started_for_turn(
                            turn_id,
                            &tid,
                            "generate_image".into(),
                            format!("{} · {}", resolved_arch.label(), image_provider.label()),
                        );
                        self.state.status_toast = Some(format!(
                            "Generating {} image via {}...",
                            resolved_arch.label(),
                            image_provider.label()
                        ));
                    } else {
                        self.state.status_toast = Some(format!(
                            "Directed [{}] prompt ready (connect live mode to render)",
                            resolved_arch.label()
                        ));
                    }
                }
            }
            "/raw-img" => {
                let mut idea_parts: Vec<&str> = Vec::new();
                if let Some(first) = arg {
                    idea_parts.push(first);
                }
                idea_parts.extend(parts);
                let idea = idea_parts.join(" ").trim().to_string();

                if idea.is_empty() {
                    self.focus = FocusPane::Composer;
                    self.composer_lines = vec!["/raw-img ".into()];
                    self.composer_row = 0;
                    self.slash_popup_open = false;
                    keep_composer = true;
                    self.state.status_toast = Some(
                        "Type a raw image prompt after `/raw-img ` and press Enter to bypass Creative Director.".into(),
                    );
                } else {
                    if !matches!(
                        self.state.screen,
                        Screen::DirectChat { .. } | Screen::TeamChat
                    ) {
                        if let Some(bh) = self.resolved_active_bot() {
                            self.load_direct_history(&bh);
                            self.state.screen = Screen::DirectChat { bot_handle: bh };
                        } else {
                            self.state.screen = Screen::TeamChat;
                        }
                    }
                    self.active_modal = None;
                    let tid = match &self.state.screen {
                        Screen::DirectChat { bot_handle } => {
                            self.active_thread_key_for_bot(bot_handle)
                        }
                        _ => "team".into(),
                    };
                    let reference_images = self.reference_images_for_prompt(&tid, &idea);
                    self.record_composer_attachments_as_artifacts(&tid, &idea);
                    let aspect_ratio = resolve_image_aspect_ratio(&idea, ImageStyleArchetype::Auto)
                        .map(str::to_string);
                    let dispatch_prompt =
                        if !reference_images.is_empty() && !idea.contains("REFERENCE IMAGE LOCK") {
                            format!("{REFERENCE_IMAGE_LOCK}\n{idea}")
                        } else {
                            idea.clone()
                        };
                    let user_msg = ChatMessage {
                        sender: "You".into(),
                        handle: "@you".into(),
                        timestamp: "just now".into(),
                        body: format!("/raw-img {idea}"),
                        thinking: None,
                        thinking_expanded: false,
                        tool_calls: Vec::new(),
                        duration_ms: None,
                        ask_card: None,
                        is_user: true,
                    };
                    self.push_message_to_thread(&tid, user_msg);
                    self.auto_follow = true;
                    if let Some(tx) = self.dispatch_tx.clone() {
                        let (turn_id, cancel) = self.allocate_turn_token();
                        let out_dir = self.active_project_dir().join(".quel/media/images");
                        let cancel_for_run = cancel.clone();
                        let _ = tx.send(BackendDispatch::GenerateImage {
                            turn_id,
                            cancel,
                            thread_id: tid.clone(),
                            prompt: dispatch_prompt,
                            provider: self.studio_image_provider,
                            out_dir,
                            reference_images,
                            aspect_ratio,
                        });
                        self.thread_runs.insert(
                            turn_id,
                            ThreadRunState::new(
                                self.studio_image_provider.label().into(),
                                None,
                                false,
                            )
                            .with_target(tid.clone(), "@studio", None)
                            .bind_turn(turn_id, cancel_for_run),
                        );
                        self.record_tool_started_for_turn(
                            turn_id,
                            &tid,
                            "generate_image".into(),
                            format!("raw-img · {}", self.studio_image_provider.label()),
                        );
                        self.state.status_toast = Some(format!(
                            "Generating raw raster image via {}...",
                            self.studio_image_provider.label()
                        ));
                    } else {
                        self.state.status_toast =
                            Some("Connect live mode to run `/raw-img` image generation.".into());
                    }
                }
            }
            "/imagegen" | "/img" | "/videogen" | "/vid" | "/videocreator" | "/reel" => {
                let kind = match cmd.as_str() {
                    "/videogen" | "/vid" => CreativePowerKind::VideoGen,
                    "/videocreator" | "/reel" => CreativePowerKind::VideoCreator,
                    _ => CreativePowerKind::ImageGen,
                };
                let mut idea_parts: Vec<&str> = Vec::new();
                if let Some(first) = arg {
                    idea_parts.push(first);
                }
                idea_parts.extend(parts);
                let idea = idea_parts.join(" ").trim().to_string();

                if idea.is_empty() {
                    // Pre-fill chat bar so user can type their prompt right away!
                    self.focus = FocusPane::Composer;
                    self.composer_lines = vec![format!("{} ", kind.command())];
                    self.composer_row = 0;
                    self.slash_popup_open = false;
                    keep_composer = true;
                    self.state.status_toast = Some(format!(
                        "Describe what you want after `{}` and press Enter — your bot will research, plan art direction & generate!",
                        kind.command()
                    ));
                } else {
                    let provider_label = match kind {
                        CreativePowerKind::ImageGen => self.studio_image_provider.label(),
                        CreativePowerKind::VideoGen => self.studio_video_provider.label(),
                        CreativePowerKind::VideoCreator => self.studio_video_provider.label(),
                    };
                    let director_prompt =
                        build_creative_director_prompt(kind, &idea, provider_label);
                    // Works in 1-on-1 DirectChat, TeamChat, or switches to active bot / TeamChat
                    if !matches!(
                        self.state.screen,
                        Screen::DirectChat { .. } | Screen::TeamChat
                    ) {
                        if let Some(bh) = self.resolved_active_bot() {
                            self.load_direct_history(&bh);
                            self.state.screen = Screen::DirectChat { bot_handle: bh };
                        } else {
                            self.state.screen = Screen::TeamChat;
                        }
                    }
                    self.focus = FocusPane::Composer;
                    self.send_chat_message(director_prompt);
                }
            }
            "/lab" | "/arena" => {
                self.state.screen = Screen::Lab;
                self.focus = FocusPane::Main;
                self.state.status_toast = Some("ModelCheck A/B Arena & quel-rea Explorer".into());
            }
            "/providers" | "/models" => {
                self.open_modal(Screen::Providers);
                self.sync_all_detected_providers();
                self.state.status_toast =
                    Some("Providers · syncing live models (r: rescan · b: backend)".into());
            }
            "/mode" | "/perm" | "/permissions" => {
                let next = arg
                    .and_then(PermissionMode::from_str_loose)
                    .unwrap_or_else(|| self.permission_mode.next());
                self.set_permission_mode(next);
                self.state.status_toast = Some(format!(
                    "Permission mode -> {} (Shift+Tab / Alt+P to cycle · plan | manual | auto-accept-edits | full-access)",
                    self.permission_mode.label()
                ));
            }
            "/settings" | "/config" => {
                self.open_modal(Screen::Settings);
                self.state.status_toast =
                    Some("Settings · Press b to toggle ExecutionBackend".into());
            }
            "/sandbox" | "/warden" => {
                let sub = arg.map(|s| s.trim()).unwrap_or("");
                let sub_lower = sub.to_ascii_lowercase();
                if sub_lower == "hosts" {
                    let proj = self.active_project_dir().to_string_lossy().into_owned();
                    let summary = if let Some(store) = &self.store {
                        let pairs = list_workspace_warden_allow_hosts(store, &proj);
                        if pairs.is_empty() {
                            "No custom workspace Warden hosts saved.".to_string()
                        } else {
                            pairs
                                .into_iter()
                                .map(|(rt, hs)| format!("{rt}: {}", hs.join(", ")))
                                .collect::<Vec<_>>()
                                .join(" · ")
                        }
                    } else {
                        "No SQLite store active.".to_string()
                    };
                    self.state.status_toast = Some(summary);
                } else if sub_lower == "clear" {
                    let proj = self.active_project_dir().to_string_lossy().into_owned();
                    if let Some(store) = &self.store {
                        let _ = clear_workspace_warden_allow_hosts(store, &proj, None);
                    }
                    self.workspace_warden_allow_hosts.clear();
                    self.state.status_toast =
                        Some("Cleared all saved workspace Warden egress hosts".into());
                } else if let Some(mode) = SandboxNetworkMode::from_str_loose(sub) {
                    self.sandbox_network_mode = mode;
                    if let Some(store) = &self.store {
                        let _ = save_sandbox_network_mode(store, mode);
                    }
                    self.state.status_toast =
                        Some(format!("Sandbox network mode -> {}", mode.label()));
                } else {
                    self.state.status_toast = Some(format!(
                        "Sandbox: {} · use `/sandbox dev`, `/sandbox strict`, `/sandbox hosts`, or `/sandbox clear`",
                        self.sandbox_network_mode.label()
                    ));
                }
            }
            "/home" | "/entry" => {
                self.state.screen = Screen::Entry;
                self.state.status_toast = Some("Entry Screen".into());
            }
            "/help" | "?" => {
                self.help_open = true;
            }
            _ => {
                self.state.status_toast = Some(format!("Unknown command: {cmd} (try /help)"));
            }
        }
        keep_composer
    }

    fn clear_active_chat_messages(&mut self) {
        match &self.state.screen {
            Screen::DirectChat { bot_handle } => {
                let tid = self.active_thread_key_for_bot(bot_handle);
                self.state.direct_messages.clear();
                self.thread_messages_cache.remove(&tid);
            }
            Screen::TeamChat => {
                self.state.team_messages.clear();
                self.thread_messages_cache.remove("team");
            }
            _ => {
                self.state.direct_messages.clear();
            }
        }
    }
}

/// Truncate `line` right after its last Unicode whitespace character (safe for multibyte
/// whitespace such as `\u{00A0}` or `\u{3000}`). Returns `true` if whitespace was found.
pub(crate) fn truncate_after_last_whitespace(line: &mut String) -> bool {
    if let Some(pos) = line.rfind(char::is_whitespace) {
        let end = pos + line[pos..].chars().next().map_or(1, char::len_utf8);
        line.truncate(end);
        true
    } else {
        false
    }
}
