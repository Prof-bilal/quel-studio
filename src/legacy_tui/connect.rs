use crate::app::App;
use crate::theme;
use crate::ui::centered_rect;
use quel_core::{
    CURATED_MCP_CATALOG, ConnectTab, CreateSkillWizard, McpConnectModal, QuelBoxSpec,
    ScheduleWizard, check_mcp_bloat_warning, colab_install_command, filter_mcp_catalog,
    generate_oracle_cloud_init, parse_natural_schedule,
};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph, Wrap};

const COLAB_GPUS: &[&str] = &["T4 (Free/Pro)", "L4 (Pro)", "A100 (Pro+)", "CPU"];

/// Phase 6: Unified `/connect` screen (BYO Colab, VPS/Quel Box, Curated MCP Marketplace).
pub fn render_connect_screen(frame: &mut Frame, app: &App, area: Rect, focused: bool) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3), // Tab bar
            Constraint::Min(12),   // Active tab body
            Constraint::Length(6), // Unified Placement Matrix
        ])
        .split(area);

    let c = &app.connect;
    let tab_style = |active: bool| {
        if active {
            Style::default()
                .fg(theme::BG)
                .bg(theme::AMBER)
                .add_modifier(Modifier::BOLD)
        } else {
            theme::muted_style()
        }
    };
    let tabs = Line::from(vec![
        Span::raw("  "),
        Span::styled(
            " [1] BYO Google Colab ",
            tab_style(c.tab == ConnectTab::Colab),
        ),
        Span::raw("  "),
        Span::styled(
            " [2] VPS / Quel Box (Tailscale) ",
            tab_style(c.tab == ConnectTab::VpsQuelBox),
        ),
        Span::raw("  "),
        Span::styled(
            " [3] MCP Marketplace ",
            tab_style(c.tab == ConnectTab::McpMarketplace),
        ),
    ]);
    frame.render_widget(
        Paragraph::new(tabs).block(theme::panel_block("Unified /connect Wizard", focused)),
        chunks[0],
    );

    match c.tab {
        ConnectTab::Colab => render_colab_tab(frame, app, chunks[1]),
        ConnectTab::VpsQuelBox => render_vps_tab(frame, app, chunks[1]),
        ConnectTab::McpMarketplace => render_mcp_marketplace_tab(frame, app, chunks[1]),
    }

    // Unified Compute Placement Matrix
    let matrix = vec![
        Line::from(vec![
            Span::styled(
                "  Local (Warden)   ",
                theme::emerald_style().add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "Fast everyday coding & chat · local Warden sandbox",
                theme::muted_style(),
            ),
        ]),
        Line::from(vec![
            Span::styled("  VPS (quel-box)   ", theme::amber_bold()),
            Span::styled(
                "24/7 PC-off schedules, @ceo/@growth, 10+ bots · clean git bundle sync",
                theme::muted_style(),
            ),
        ]),
        Line::from(vec![
            Span::styled(
                "  Colab (GPU Burst)",
                Style::default()
                    .fg(theme::PRIMARY)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "Heavy builds, ML, FLUX imagegen, video · Semaphore(1) + 5m auto-stop",
                theme::muted_style(),
            ),
        ]),
        Line::from(vec![
            Span::styled("  Auto Offload     ", theme::emerald_style()),
            Span::styled(
                "Local while RAM free -> spill to VPS (<20% RAM) -> GPU burst to Colab",
                theme::muted_style(),
            ),
        ]),
    ];
    frame.render_widget(
        Paragraph::new(matrix)
            .block(theme::panel_block(
                "Agent Compute Placement Matrix (choose in /create-bot or /schedule)",
                false,
            ))
            .wrap(Wrap { trim: false }),
        chunks[2],
    );
}

fn render_colab_tab(frame: &mut Frame, app: &App, area: Rect) {
    let c = &app.connect;
    let (inst_bin, inst_args) = colab_install_command();
    let inst_cmd = format!("{inst_bin} {}", inst_args.join(" "));
    let gpu = COLAB_GPUS[c.colab_gpu_idx % COLAB_GPUS.len()];
    let mode = if c.colab_oneshot {
        "One-Shot (`colab run` · zero-leak auto-teardown)"
    } else {
        "Persistent Burst (`colab new` + `colab ssh` · 5-min auto-stop)"
    };

    let lines = vec![
        Line::from(vec![
            Span::styled("  1. CLI Status:   ", theme::muted_style()),
            if c.colab_status.installed {
                Span::styled(
                    "✓ google-colab-cli installed",
                    theme::emerald_style().add_modifier(Modifier::BOLD),
                )
            } else {
                Span::styled(
                    format!("○ Not installed  ([i] Install: `{inst_cmd}`)"),
                    theme::amber_bold(),
                )
            },
        ]),
        Line::from(vec![
            Span::styled("  2. OAuth2 Auth:  ", theme::muted_style()),
            if c.colab_status.authenticated {
                Span::styled(
                    format!("✓ {}", c.colab_status.usage_summary),
                    theme::emerald_style(),
                )
            } else {
                Span::styled(
                    "○ Not signed in  ([l] Run `colab login` in browser · 100% ToS-safe BYO)",
                    theme::amber_bold(),
                )
            },
        ]),
        Line::from(vec![
            Span::styled("  3. Default GPU:  ", theme::muted_style()),
            Span::styled(gpu, theme::amber_bold()),
            Span::styled("  [g: cycle GPU]", theme::muted_style()),
        ]),
        Line::from(vec![
            Span::styled("  4. Burst Mode:   ", theme::muted_style()),
            Span::styled(mode, Style::default().fg(theme::PRIMARY)),
            Span::styled("  [m: toggle]", theme::muted_style()),
        ]),
        Line::from(""),
        Line::from(vec![
            Span::styled("  Actions: ", theme::muted_style()),
            Span::styled(
                "[r] Probe Colab  ",
                theme::emerald_style().add_modifier(Modifier::BOLD),
            ),
            Span::styled("[i] Install CLI  ", theme::amber_bold()),
            Span::styled("[l] Browser Login (`colab login`)  ", theme::amber_bold()),
            Span::styled(
                "[b] Set Backend = Colab",
                Style::default().fg(theme::PRIMARY),
            ),
        ]),
    ];
    frame.render_widget(
        Paragraph::new(lines)
            .block(theme::panel_block(
                "BYO Google Colab GPU Burst (/connect colab)",
                false,
            ))
            .wrap(Wrap { trim: false }),
        area,
    );
}

fn render_vps_tab(frame: &mut Frame, app: &App, area: Rect) {
    let c = &app.connect;
    let modes = [
        "[a] Path A: Auto-Discover Tailnet",
        "[b] Path B: Fresh VPS (cloud-init)",
        "[c] Path C: Existing VPS (user@ip)",
    ];
    let mut header_spans = vec![Span::raw("  ")];
    for (idx, m) in modes.iter().enumerate() {
        let st = if idx == c.vps_mode {
            theme::amber_bold()
        } else {
            theme::muted_style()
        };
        header_spans.push(Span::styled(format!(" {m} "), st));
        if idx + 1 < modes.len() {
            header_spans.push(Span::styled("│", theme::muted_style()));
        }
    }

    let mut lines = vec![
        Line::from(header_spans),
        Line::from(Span::styled(
            "  [a/b/c or ←/→: switch path · r: scan Tailscale · e: export setup · s: set Backend = VPS]",
            theme::muted_style(),
        )),
        Line::from(""),
    ];

    match c.vps_mode {
        0 => {
            lines.push(Line::from(Span::styled(
                "  Zero-Port-Forwarding Auto-Discovery (`tailscale status --json`):",
                Style::default()
                    .fg(theme::PRIMARY)
                    .add_modifier(Modifier::BOLD),
            )));
            if c.tailscale_peers.is_empty() {
                lines.push(Line::from(Span::styled(
                    "  No Linux Tailscale peers scanned yet. Press [r] to scan your Tailnet.",
                    theme::muted_style(),
                )));
            } else {
                for p in &c.tailscale_peers {
                    let dot = if p.online {
                        "● ONLINE "
                    } else {
                        "○ OFFLINE"
                    };
                    lines.push(Line::from(vec![
                        Span::styled(
                            format!("  {dot} "),
                            if p.online {
                                theme::emerald_style()
                            } else {
                                theme::muted_style()
                            },
                        ),
                        Span::styled(format!("{:<20} ", p.hostname), theme::amber_bold()),
                        Span::styled(
                            format!("{:<16} ", p.ip),
                            Style::default().fg(theme::PRIMARY),
                        ),
                        Span::styled(&p.dns_name, theme::muted_style()),
                    ]));
                }
            }
        }
        1 => {
            let preview = generate_oracle_cloud_init(&QuelBoxSpec {
                hostname: c.vps_hostname.clone(),
                ssh_user: "ubuntu".into(),
                tailscale_authkey_placeholder: c.vps_authkey.clone(),
            });
            lines.push(Line::from(Span::styled(
                "  Paste into Oracle Always Free (24GB ARM) / Hetzner / DO User Data (Tailscale SSH + UFW lockdown + Warden + linger):",
                theme::emerald_style(),
            )));
            for l in preview.lines().take(12) {
                lines.push(Line::from(Span::styled(
                    format!("  {l}"),
                    theme::muted_style(),
                )));
            }
        }
        _ => {
            lines.push(Line::from(vec![
                Span::styled("  Target SSH Host: ", theme::muted_style()),
                Span::styled(&c.vps_user_host, theme::amber_bold()),
            ]));
            lines.push(Line::from(Span::styled(
                "  1-Line Bootstrap installs: [1/4 Tailscale SSH] -> [2/4 UFW tailscale0] -> [3/4 Bubblewrap + Warden] -> [4/4 loginctl linger]",
                Style::default().fg(theme::PRIMARY),
            )));
            lines.push(Line::from(Span::styled(
                "  Press [e] to write bootstrap script to /tmp/quel-box-bootstrap.sh",
                theme::emerald_style(),
            )));
        }
    }

    frame.render_widget(
        Paragraph::new(lines)
            .block(theme::panel_block(
                "VPS / Quel Box Zero-Friction Connect (/connect vps)",
                false,
            ))
            .wrap(Wrap { trim: false }),
        area,
    );
}

fn render_mcp_marketplace_tab(frame: &mut Frame, app: &App, area: Rect) {
    let c = &app.connect;
    let items = filter_mcp_catalog(&c.mcp_search, c.mcp_category_filter);
    let cat_label = match c.mcp_category_filter {
        None => format!("All ({} connectors)", CURATED_MCP_CATALOG.len()),
        Some(cat) => cat.label().to_string(),
    };
    let search_label = if c.mcp_search_active {
        format!("Search: {}█", c.mcp_search)
    } else if !c.mcp_search.is_empty() {
        format!("Search: {} [s]", c.mcp_search)
    } else {
        "[s] Search (gmail, drive, buffer...)".into()
    };

    let mut lines = vec![Line::from(vec![
        Span::styled(
            format!("  Category [f]: {cat_label}  "),
            theme::amber_bold(),
        ),
        Span::styled(
            format!("· Connected: {}  · ", c.connected_mcps.len()),
            theme::emerald_style(),
        ),
        Span::styled(
            search_label,
            if c.mcp_search_active {
                theme::amber_bold()
            } else {
                theme::muted_style()
            },
        ),
    ])];
    if let Some(warn) = check_mcp_bloat_warning(c.connected_mcps.len()) {
        lines.push(Line::from(Span::styled(
            format!("  ⚠ {warn}"),
            theme::coral_style(),
        )));
    }
    lines.push(Line::from(""));

    let cur = if items.is_empty() {
        0
    } else {
        c.mcp_cursor % items.len()
    };
    // Window visible items around cursor so Up/Down always stays on screen!
    let header_rows = lines.len();
    let max_visible = (area.height as usize)
        .saturating_sub(header_rows + 4)
        .max(3);
    let start = cur.saturating_sub(max_visible.saturating_sub(2));
    for (idx, entry) in items.iter().enumerate().skip(start).take(max_visible) {
        let sel = idx == cur;
        let is_on = c.connected_mcps.iter().any(|id| id == entry.id);
        let marker = if sel { "▸ " } else { "  " };
        let badge = if is_on { "[x] " } else { "[ ] " };
        let st = if sel {
            theme::amber_bold()
        } else if is_on {
            theme::emerald_style()
        } else {
            Style::default().fg(theme::PRIMARY)
        };
        let auth_tag = if entry.requires_secret {
            format!("key:{}", entry.secret_env_hint)
        } else {
            "no-key".into()
        };
        lines.push(Line::from(vec![
            Span::styled(format!("  {marker}{badge}"), st),
            Span::styled(format!("{:<24} ", entry.name), st),
            Span::styled(format!("{:<15} ", entry.transport), theme::muted_style()),
            Span::styled(
                format!("~{:>4} tok · {auth_tag}", entry.est_tokens),
                theme::muted_style(),
            ),
        ]));
        if sel {
            lines.push(Line::from(Span::styled(
                format!("        {} ({})", entry.description, entry.namespace),
                theme::muted_style(),
            )));
        }
    }

    frame.render_widget(
        Paragraph::new(lines)
            .block(theme::panel_block(
                "Curated MCP Marketplace (registry.modelcontextprotocol.io -> quel-mcp-mux)",
                false,
            ))
            .wrap(Wrap { trim: false }),
        area,
    );
}

/// Phase 6: 4-step `/create-skill` modal.
pub fn render_create_skill_modal(frame: &mut Frame, w: &CreateSkillWizard, area: Rect) {
    let modal = centered_rect(76, 76, area);
    frame.render_widget(Clear, modal);

    let outer = theme::modal_block("Create Skill (/create-skill)");
    let inner = outer.inner(modal);
    frame.render_widget(outer, modal);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(2),
            Constraint::Min(10),
            Constraint::Length(2),
        ])
        .split(inner);

    let steps = [
        "1. Name & Goal",
        "2. Triggers & Tools",
        "3. Steps & Check",
        "4. Preview & Save",
    ];
    let mut spans = vec![Span::raw(" ")];
    for (idx, label) in steps.iter().enumerate() {
        let st = if idx == w.step {
            Style::default()
                .fg(theme::BG)
                .bg(theme::AMBER)
                .add_modifier(Modifier::BOLD)
        } else if idx < w.step {
            theme::emerald_style()
        } else {
            theme::muted_style()
        };
        spans.push(Span::styled(format!(" {label} "), st));
        if idx + 1 < steps.len() {
            spans.push(Span::styled(" › ", theme::muted_style()));
        }
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), chunks[0]);

    if let Some(path) = &w.created_path {
        let done = vec![
            Line::from(""),
            Line::from(Span::styled(
                "  ✓ SKILL.md Created & SHA-256 Lockfile Updated!",
                theme::emerald_style().add_modifier(Modifier::BOLD),
            )),
            Line::from(""),
            Line::from(vec![
                Span::styled("  Path:   ", theme::muted_style()),
                Span::styled(path, theme::amber_bold()),
            ]),
            Line::from(vec![
                Span::styled("  SHA256: ", theme::muted_style()),
                Span::styled(
                    w.created_sha256.as_deref().unwrap_or(""),
                    Style::default().fg(theme::PRIMARY),
                ),
            ]),
            Line::from(""),
            Line::from(Span::styled(
                "  Registered in /skills immediately. Press [Esc] or [Enter] to close.",
                theme::muted_style(),
            )),
        ];
        frame.render_widget(Paragraph::new(done).wrap(Wrap { trim: false }), chunks[1]);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                " [Enter/Esc] Done",
                theme::muted_style(),
            ))),
            chunks[2],
        );
        return;
    }

    let field_line = |label: &str, val: &str, active: bool| -> Line<'static> {
        let st = if active {
            theme::amber_bold()
        } else {
            Style::default().fg(theme::PRIMARY)
        };
        Line::from(vec![
            Span::styled(format!("  {label:<16} "), theme::muted_style()),
            Span::styled(
                if active {
                    format!("{val}█")
                } else {
                    val.to_string()
                },
                st,
            ),
        ])
    };

    let body = match w.step {
        0 => vec![
            Line::from(""),
            field_line("Skill Name:", &w.name, w.field_focus == 0),
            Line::from(""),
            field_line("Description:", &w.description, w.field_focus == 1),
            Line::from(""),
            Line::from(vec![
                Span::styled(
                    "  Scope [Space]:   ",
                    if w.field_focus == 2 {
                        theme::amber_bold()
                    } else {
                        theme::muted_style()
                    },
                ),
                Span::styled(
                    if w.save_global {
                        "Global (~/.local/share/quel/skills)"
                    } else {
                        "Project (.quel/skills)"
                    },
                    if w.field_focus == 2 {
                        theme::amber_bold()
                    } else {
                        theme::emerald_style()
                    },
                ),
            ]),
        ],
        1 => vec![
            Line::from(""),
            field_line("Triggers:", &w.triggers, w.field_focus == 0),
            Line::from(""),
            field_line("Tools / MCPs:", &w.tools, w.field_focus == 1),
        ],
        2 => vec![
            Line::from(""),
            field_line("Steps (; sep):", &w.steps_text, w.field_focus == 0),
            Line::from(""),
            field_line("Verify Check:", &w.verification_check, w.field_focus == 1),
        ],
        _ => {
            let preview = quel_core::render_skill_markdown(&w.to_draft());
            preview
                .lines()
                .take(15)
                .map(|l| {
                    Line::from(Span::styled(
                        format!("  {l}"),
                        Style::default().fg(theme::PRIMARY),
                    ))
                })
                .collect()
        }
    };
    frame.render_widget(Paragraph::new(body).wrap(Wrap { trim: false }), chunks[1]);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            " [Tab] Switch field · [Enter] Next / Save SKILL.md · [Shift+Tab] Back · [Esc] Cancel",
            theme::muted_style(),
        ))),
        chunks[2],
    );
}

/// Phase 6: Natural-language `/schedule` modal.
pub fn render_schedule_modal(frame: &mut Frame, w: &ScheduleWizard, area: Rect) {
    let modal = centered_rect(74, 62, area);
    frame.render_widget(Clear, modal);

    let outer = theme::modal_block("Schedule Bot (/schedule)");
    let inner = outer.inner(modal);
    frame.render_widget(outer, modal);

    let parsed = parse_natural_schedule(&w.when_text);
    let fl = |label: &str, val: &str, active: bool| -> Line<'static> {
        let st = if active {
            theme::amber_bold()
        } else {
            Style::default().fg(theme::PRIMARY)
        };
        Line::from(vec![
            Span::styled(format!("  {label:<16} "), theme::muted_style()),
            Span::styled(
                if active {
                    format!("{val}█")
                } else {
                    val.to_string()
                },
                st,
            ),
        ])
    };

    let mut lines = vec![
        Line::from(""),
        fl("Bot Handle:", &w.bot_handle, w.field_focus == 0),
        Line::from(""),
        fl("When (NL):", &w.when_text, w.field_focus == 1),
        Line::from(vec![
            Span::styled("  Parsed Timer:    ", theme::muted_style()),
            Span::styled(
                format!("OnCalendar={parsed}"),
                theme::emerald_style().add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(""),
        fl("Prompt / Task:", &w.prompt, w.field_focus == 2),
        Line::from(""),
        Line::from(vec![
            Span::styled("  Compute:         ", theme::muted_style()),
            Span::styled(
                w.target.label(),
                if w.field_focus == 3 {
                    theme::amber_bold()
                } else {
                    theme::emerald_style()
                },
            ),
            Span::styled(
                if w.field_focus == 3 {
                    "  [Space/←/→ cycle]"
                } else {
                    ""
                },
                theme::muted_style(),
            ),
        ]),
        Line::from(""),
    ];

    if let Some(done) = &w.saved_summary {
        lines.push(Line::from(Span::styled(
            format!("  ✓ {done}"),
            theme::emerald_style().add_modifier(Modifier::BOLD),
        )));
    } else {
        lines.push(Line::from(Span::styled(
            "  [Tab/↑↓] Field · [Space/←/→] Cycle Compute (on field 4) · [Enter] Save Timer · [Esc] Close",
            theme::muted_style(),
        )));
    }

    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

/// Real interactive floating modal to connect/configure/disconnect an MCP connector (Keychain + quel.db).
pub fn render_mcp_connect_modal(frame: &mut Frame, m: &McpConnectModal, area: Rect) {
    let modal = centered_rect(74, 58, area);
    frame.render_widget(Clear, modal);

    let outer = theme::modal_block(format!("Connect MCP · {}", m.name));
    let inner = outer.inner(modal);
    frame.render_widget(outer, modal);

    let masked_secret = if m.secret_input.is_empty() {
        if m.already_connected {
            "(saved in OS Keychain — type to replace)".into()
        } else if m.requires_secret {
            format!("(paste {} here)", m.secret_env_hint)
        } else {
            "(no API key required — ready to connect!)".into()
        }
    } else {
        "•".repeat(m.secret_input.len().min(36))
    };

    let fl = |label: &str, val: &str, active: bool| -> Line<'static> {
        let st = if active {
            theme::amber_bold()
        } else {
            Style::default().fg(theme::PRIMARY)
        };
        Line::from(vec![
            Span::styled(format!("  {label:<18} "), theme::muted_style()),
            Span::styled(
                if active {
                    format!("{val}█")
                } else {
                    val.to_string()
                },
                st,
            ),
        ])
    };

    let mut lines = vec![
        Line::from(""),
        Line::from(vec![
            Span::styled("  Connector:         ", theme::muted_style()),
            Span::styled(&m.name, theme::amber_bold()),
            Span::styled(
                format!("  ({} · {})", m.category, m.transport),
                theme::muted_style(),
            ),
        ]),
        Line::from(vec![
            Span::styled("  Status:            ", theme::muted_style()),
            if m.already_connected {
                Span::styled(
                    "● CONNECTED (persisted in quel.db)",
                    theme::emerald_style().add_modifier(Modifier::BOLD),
                )
            } else {
                Span::styled("○ Not connected yet", theme::muted_style())
            },
        ]),
        Line::from(""),
        fl("Command / URL:", &m.command_or_url, m.field_focus == 0),
        Line::from(""),
        fl(
            if m.secret_env_hint.is_empty() {
                "Auth Token:"
            } else {
                &m.secret_env_hint
            },
            &masked_secret,
            m.field_focus == 1,
        ),
        Line::from(""),
        Line::from(Span::styled(
            "  Security: Token is stored in OS Keychain (never in quel.db) & gated by Warden.",
            theme::muted_style(),
        )),
        Line::from(""),
    ];

    let mut footer = vec![
        Span::styled(
            "  [Enter] Save & Connect  ",
            theme::emerald_style().add_modifier(Modifier::BOLD),
        ),
        Span::styled("· [Tab] Switch field  ", theme::muted_style()),
    ];
    if m.already_connected {
        footer.push(Span::styled(
            "· [Ctrl+D] Disconnect  ",
            theme::coral_style(),
        ));
    }
    footer.push(Span::styled("· [Esc] Cancel", theme::muted_style()));
    lines.push(Line::from(footer));

    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}
