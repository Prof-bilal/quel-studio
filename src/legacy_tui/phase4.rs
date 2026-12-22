use crate::app::{App, DevStudioTab};
use crate::theme;
use quel_core::ReaCertainty;
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Padding, Paragraph, Wrap};

/// Phase 4.1a: /workflows Autonomous Objective Loops
pub fn render_workflows(frame: &mut Frame, app: &App, area: Rect, focused: bool) {
    let len = app.state.workflows.len().max(1);
    let cursor = app.list_cursor % len;

    let mut lines = vec![
        Line::from(Span::styled(
            "  Autonomous Objective Loops · [Space/Enter: pause/resume · n: Add Starter Template · s: /schedule]",
            theme::muted_style(),
        )),
        Line::from(""),
    ];

    for (idx, w) in app.state.workflows.iter().enumerate() {
        let sel = focused && idx == cursor;
        let badge = if w.active { "[ACTIVE] " } else { "[PAUSED] " };
        let st = if sel {
            Style::default()
                .fg(theme::AMBER)
                .bg(theme::BORDER)
                .add_modifier(Modifier::BOLD)
        } else if w.active {
            theme::emerald_style()
        } else {
            theme::muted_style()
        };
        lines.push(Line::from(vec![
            Span::styled(format!("  {badge}"), st),
            Span::styled(
                format!("{:<30} ", w.name),
                Style::default()
                    .fg(theme::PRIMARY)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{:<14} ", w.schedule),
                Style::default().fg(theme::AMBER),
            ),
            Span::styled(
                format!("{} · {}", w.owner, w.last_run),
                theme::muted_style(),
            ),
        ]));
        lines.push(Line::from(Span::styled(
            format!("           Objective: {}", w.objective),
            theme::muted_style(),
        )));
        lines.push(Line::from(""));
    }

    frame.render_widget(
        Paragraph::new(lines)
            .block(theme::panel_block(
                "Autonomous Workflows (/workflows)",
                focused,
            ))
            .wrap(Wrap { trim: false }),
        area,
    );
}

/// Phase 4.1b: /market-yourself Screen (Trend Radar + taste.rs + $0 Buffer/IG/YT Queue)
pub fn render_market_yourself(frame: &mut Frame, app: &App, area: Rect, focused: bool) {
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Percentage(52), Constraint::Percentage(48)])
        .split(area);

    let top = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(54), Constraint::Percentage(46)])
        .split(rows[0]);

    // Trend Radar
    let mut trend_lines = Vec::new();
    for hit in &app.state.trend_hits {
        trend_lines.push(Line::from(vec![
            Span::styled(format!(" [{:>2}] ", hit.score), theme::amber_bold()),
            Span::styled(format!("{:<9} ", hit.source), theme::emerald_style()),
            Span::styled(
                &hit.topic,
                Style::default()
                    .fg(theme::PRIMARY)
                    .add_modifier(Modifier::BOLD),
            ),
        ]));
        trend_lines.push(Line::from(Span::styled(
            format!("      Angle: {}", hit.angle),
            theme::muted_style(),
        )));
    }
    frame.render_widget(
        Paragraph::new(trend_lines)
            .block(theme::panel_block("Trend Radar Hits", focused))
            .wrap(Wrap { trim: false }),
        top[0],
    );

    // taste.rs Confidence Rules
    let mut taste_lines = Vec::new();
    for rule in &app.state.taste_rules {
        taste_lines.push(Line::from(vec![
            Span::styled(
                format!(" {}% ", rule.confidence),
                theme::emerald_style().add_modifier(Modifier::BOLD),
            ),
            Span::styled(&rule.rule, Style::default().fg(theme::PRIMARY)),
        ]));
        taste_lines.push(Line::from(Span::styled(
            format!("      {}", rule.source),
            theme::muted_style(),
        )));
    }
    frame.render_widget(
        Paragraph::new(taste_lines)
            .block(theme::panel_block("taste.rs Confidence Rules", false))
            .wrap(Wrap { trim: false }),
        top[1],
    );

    // $0 Buffer Queue-Drip / IG / YT Schedule
    let mut pub_lines = vec![
        Line::from(Span::styled(
            "  $0 Buffer Queue-Drip · Daily Cap: 1 / 3 · Approval-gated via /approve",
            theme::muted_style(),
        )),
        Line::from(""),
    ];
    for slot in &app.state.publish_slots {
        pub_lines.push(Line::from(vec![
            Span::styled(format!("  {:<20} ", slot.channel), theme::amber_bold()),
            Span::styled(format!("{:<15} ", slot.time), theme::emerald_style()),
            Span::styled(
                format!("{:<44} ", slot.title),
                Style::default().fg(theme::PRIMARY),
            ),
            Span::styled(&slot.status, theme::muted_style()),
        ]));
    }
    frame.render_widget(
        Paragraph::new(pub_lines)
            .block(theme::panel_block(
                "Publishing Schedule ($0 Buffer / IG / YT)",
                false,
            ))
            .wrap(Wrap { trim: false }),
        rows[1],
    );
}

/// 5-Stage Marketing Studio `/dev-studio` UI:
/// `[1]Brief [2]Bible [3]Storyboard [4]Render [5]Publish`
pub fn render_dev_studio(frame: &mut Frame, app: &App, area: Rect, focused: bool) {
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(2), // 5-stage tab strip + bottom hairline
            Constraint::Min(10),   // Active stage content
        ])
        .split(area);

    render_studio_tab_bar(frame, app, rows[0]);

    match app.studio_tab {
        DevStudioTab::Brief => render_studio_brief(frame, app, rows[1]),
        DevStudioTab::Bible => render_studio_bible(frame, app, rows[1]),
        DevStudioTab::Storyboard => render_studio_storyboard(frame, app, rows[1]),
        DevStudioTab::Render => render_studio_gallery(frame, app, rows[1], focused),
        DevStudioTab::Publish => render_studio_keys_and_models(frame, app, rows[1], focused),
    }
}

fn render_studio_brief(frame: &mut Frame, app: &App, area: Rect) {
    let b = &app.studio_project.brief;
    let lines = vec![
        Line::from(Span::styled(
            format!(
                "  STAGE 1: POSITIONING BRIEF (brief.json) · worktree/studio/{}/{}/",
                app.studio_project.bot_handle, app.studio_project.slug
            ),
            theme::amber_bold(),
        )),
        Line::from(""),
        Line::from(vec![
            Span::styled("  Product:   ", theme::muted_style()),
            Span::styled(
                &b.product_name,
                Style::default()
                    .fg(theme::PRIMARY)
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(vec![
            Span::styled("  Tagline:   ", theme::muted_style()),
            Span::styled(&b.tagline, Style::default().fg(theme::PRIMARY)),
        ]),
        Line::from(vec![
            Span::styled("  Audience:  ", theme::muted_style()),
            Span::styled(&b.target_audience, Style::default().fg(theme::PRIMARY)),
        ]),
        Line::from(vec![
            Span::styled("  Pain:      ", theme::muted_style()),
            Span::styled(&b.pain_point, Style::default().fg(theme::PRIMARY)),
        ]),
        Line::from(vec![
            Span::styled("  Proof:     ", theme::muted_style()),
            Span::styled(&b.key_proof, theme::emerald_style()),
        ]),
        Line::from(vec![
            Span::styled("  CTA:       ", theme::muted_style()),
            Span::styled(&b.cta, theme::amber_bold()),
        ]),
        Line::from(vec![
            Span::styled("  Channels:  ", theme::muted_style()),
            Span::styled(b.channels.join(" · "), Style::default().fg(theme::PRIMARY)),
        ]),
        Line::from(""),
        Line::from(Span::styled(
            "  [r] Save brief.json & studio-bible.json · [R] Full dual 16:9 + 9:16 build · [a] Toggle aspect · [d] Queue drip",
            theme::muted_style(),
        )),
    ];
    frame.render_widget(
        Paragraph::new(lines).wrap(Wrap { trim: false }).block(
            Block::default()
                .padding(Padding::new(0, 1, 1, 0))
                .style(Style::default().bg(theme::BG)),
        ),
        area,
    );
}

fn render_studio_bible(frame: &mut Frame, app: &App, area: Rect) {
    let sb = &app.studio_project.bible;
    let mut lines = vec![
        Line::from(Span::styled(
            "  STAGE 2: VISUAL & AUDIO BIBLE (studio-bible.json)",
            theme::amber_bold(),
        )),
        Line::from(""),
        Line::from(vec![
            Span::styled("  Palette:       ", theme::muted_style()),
            Span::styled(
                sb.palette_hex.join("  "),
                Style::default().fg(theme::PRIMARY),
            ),
        ]),
        Line::from(vec![
            Span::styled("  Fonts:         ", theme::muted_style()),
            Span::styled(sb.fonts.join(" · "), Style::default().fg(theme::PRIMARY)),
        ]),
        Line::from(vec![
            Span::styled("  9:16 SafeZone: ", theme::muted_style()),
            Span::styled(
                format!(
                    "top {}px · bottom {}px (Reels/Shorts caption clearance) · left {}px · right {}px",
                    sb.safe_zone_9x16.top_px,
                    sb.safe_zone_9x16.bottom_px,
                    sb.safe_zone_9x16.left_px,
                    sb.safe_zone_9x16.right_px
                ),
                theme::emerald_style(),
            ),
        ]),
        Line::from(vec![
            Span::styled("  16:9 SafeZone: ", theme::muted_style()),
            Span::styled(
                format!(
                    "top {}px · bottom {}px · left {}px · right {}px",
                    sb.safe_zone_16x9.top_px,
                    sb.safe_zone_16x9.bottom_px,
                    sb.safe_zone_16x9.left_px,
                    sb.safe_zone_16x9.right_px
                ),
                Style::default().fg(theme::PRIMARY),
            ),
        ]),
        Line::from(vec![
            Span::styled("  Voice Profile: ", theme::muted_style()),
            Span::styled(
                format!(
                    "{} ({} · {:.1}x)",
                    sb.voice_profile.engine, sb.voice_profile.voice_id, sb.voice_profile.speed
                ),
                Style::default().fg(theme::PRIMARY),
            ),
        ]),
        Line::from(""),
        Line::from(Span::styled(
            format!("  LOCKED VISUAL ANCHORS ({}):", sb.anchors.len()),
            theme::muted_style(),
        )),
    ];
    if sb.anchors.is_empty() {
        lines.push(Line::from(Span::styled(
            "    (none locked yet — FLUX.2-klein-4B / Soul ID seeds & reference PNGs persist here)",
            theme::muted_style(),
        )));
    } else {
        for a in &sb.anchors {
            lines.push(Line::from(format!(
                "    • {} [seed={}] -> {}",
                a.label,
                a.locked_seed,
                a.reference_png.display()
            )));
        }
    }
    frame.render_widget(
        Paragraph::new(lines).wrap(Wrap { trim: false }).block(
            Block::default()
                .padding(Padding::new(0, 1, 1, 0))
                .style(Style::default().bg(theme::BG)),
        ),
        area,
    );
}

fn render_studio_tab_bar(frame: &mut Frame, app: &App, area: Rect) {
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(68), Constraint::Percentage(32)])
        .split(area);

    let pill = |active: bool| {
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
        Span::raw(" "),
        Span::styled(" [1]Brief ", pill(app.studio_tab == DevStudioTab::Brief)),
        Span::raw(" "),
        Span::styled(" [2]Bible ", pill(app.studio_tab == DevStudioTab::Bible)),
        Span::raw(" "),
        Span::styled(
            " [3]Storyboard ",
            pill(app.studio_tab == DevStudioTab::Storyboard),
        ),
        Span::raw(" "),
        Span::styled(
            format!(" [4]Render ({}) ", app.state.studio_assets.len()),
            pill(app.studio_tab == DevStudioTab::Render),
        ),
        Span::raw(" "),
        Span::styled(
            " [5]Publish ",
            pill(app.studio_tab == DevStudioTab::Publish),
        ),
    ]);

    let aspect_badge = Span::styled(
        if app.studio_aspect_9x16 {
            "[9:16]  "
        } else {
            "[16:9]  "
        },
        theme::amber_bold(),
    );
    let key_badge = match crate::app::cloud_provider_for_image_provider(app.studio_image_provider) {
        Some(cid) if app.connected_cloud_providers.contains(&cid) => Span::styled(
            "● Key Ready ",
            theme::emerald_style().add_modifier(Modifier::BOLD),
        ),
        Some(_) => Span::styled("○ No Key [k] ", theme::amber_bold()),
        None => Span::styled("● $0 Free ", theme::emerald_style()),
    };
    let right_status = Line::from(vec![aspect_badge, key_badge]).right_aligned();

    let bar_block = Block::default()
        .borders(Borders::BOTTOM)
        .border_style(Style::default().fg(theme::BORDER))
        .style(Style::default().bg(theme::BG));

    frame.render_widget(Paragraph::new(tabs).block(bar_block.clone()), cols[0]);
    frame.render_widget(Paragraph::new(right_status).block(bar_block), cols[1]);
}

fn render_studio_gallery(frame: &mut Frame, app: &App, area: Rect, focused: bool) {
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(38), Constraint::Percentage(62)])
        .split(area);

    let filtered = app.filtered_studio_assets();
    let sel_idx = if filtered.is_empty() {
        0
    } else {
        app.state.selected_studio_asset.min(filtered.len() - 1)
    };

    // Left column: compact 1-line-per-asset list with single subtle vertical divider
    let mut list_lines = vec![
        Line::from(vec![
            Span::styled(
                "  ASSETS  ",
                Style::default()
                    .fg(theme::MUTED)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("[a: {}]", app.studio_asset_filter.label()),
                theme::amber_bold(),
            ),
        ]),
        Line::from(""),
    ];

    if filtered.is_empty() {
        list_lines.push(Line::from(Span::styled(
            "  No matching media assets yet.",
            theme::muted_style(),
        )));
        list_lines.push(Line::from(Span::styled(
            "  Press [g] or type /imagegen <idea>",
            theme::muted_style(),
        )));
    } else {
        for (idx, asset) in filtered.iter().enumerate() {
            let sel = idx == sel_idx;
            let lower_kind = asset.kind.to_lowercase();
            let icon = if lower_kind.contains("mp4") || lower_kind.contains("video") {
                "▶"
            } else if lower_kind.contains("svg") {
                "◆"
            } else {
                "▪"
            };
            let row_style = if sel {
                Style::default()
                    .fg(theme::AMBER)
                    .bg(theme::SURFACE)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme::PRIMARY)
            };
            let title_trim: String = asset.title.chars().take(28).collect();
            list_lines.push(Line::from(vec![
                Span::styled(if sel { " ▸ " } else { "   " }, row_style),
                Span::styled(
                    format!("{icon} "),
                    if sel {
                        theme::amber_bold()
                    } else {
                        theme::muted_style()
                    },
                ),
                Span::styled(format!("{title_trim:<28} "), row_style),
                Span::styled(&asset.resolution, theme::muted_style()),
            ]));
        }
    }

    let left_block = Block::default()
        .borders(Borders::RIGHT)
        .border_style(Style::default().fg(if focused {
            theme::BORDER
        } else {
            theme::SURFACE
        }))
        .padding(Padding::new(0, 1, 1, 0))
        .style(Style::default().bg(theme::BG));
    frame.render_widget(Paragraph::new(list_lines).block(left_block), cols[0]);

    // Right column: clean Preview card + Engine status + concise Action bar
    let mut right_lines = Vec::new();
    let mut pending_raster_rect: Option<Rect> = None;
    if let Some(asset) = filtered.get(sel_idx) {
        right_lines.push(Line::from(vec![
            Span::styled(
                "  PREVIEW  ",
                Style::default()
                    .fg(theme::MUTED)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(&asset.title, theme::amber_bold()),
        ]));
        right_lines.push(Line::from(""));
        right_lines.push(Line::from(vec![
            Span::styled("  Type:  ", theme::muted_style()),
            Span::styled(
                format!("{} · {}", asset.kind, asset.resolution),
                Style::default().fg(theme::PRIMARY),
            ),
        ]));
        right_lines.push(Line::from(vec![
            Span::styled("  Path:  ", theme::muted_style()),
            Span::styled(
                asset
                    .resolved_path()
                    .unwrap_or_else(|| asset.metadata.clone()),
                theme::muted_style(),
            ),
        ]));
        right_lines.push(Line::from(""));

        // Lazy `ratatui-image` keyframe preview (max 960x540, dropped on screen leave)
        if let Some(p_str) = asset.resolved_path() {
            let p = std::path::Path::new(&p_str);
            app.ensure_studio_preview_loaded(p);
            if let Some(cache) = app.studio_preview_cache.borrow().as_ref()
                && cache.source_path == p
                && cols[1].height > 14
            {
                let img_area = Rect::new(
                    cols[1].x.saturating_add(3),
                    cols[1].y.saturating_add(6),
                    cols[1].width.saturating_sub(6).min(56),
                    8.min(cols[1].height.saturating_sub(12)),
                );
                if img_area.width >= 8 && img_area.height >= 4 {
                    for _ in 0..img_area.height {
                        right_lines.push(Line::from(""));
                    }
                    pending_raster_rect = Some(img_area);
                }
            }
        }
        if pending_raster_rect.is_none() {
            for row in asset.preview_art.iter().take(6) {
                right_lines.push(Line::from(Span::styled(
                    format!("  {row}"),
                    Style::default().fg(theme::AMBER),
                )));
            }
        }
    } else {
        right_lines.push(Line::from(Span::styled(
            "  PREVIEW",
            Style::default()
                .fg(theme::MUTED)
                .add_modifier(Modifier::BOLD),
        )));
        right_lines.push(Line::from(""));
        right_lines.push(Line::from(Span::styled(
            "  Type `/imagegen <idea>` or `/videocreator <idea>` below, or press [g] to test.",
            theme::muted_style(),
        )));
    }

    let img_est = quel_core::estimate_imagegen_cost(app.studio_image_provider, 1);
    let vid_est = quel_core::estimate_videogen_cost(app.studio_video_provider, 5);
    let img_key_status =
        match crate::app::cloud_provider_for_image_provider(app.studio_image_provider) {
            Some(cid) if app.connected_cloud_providers.contains(&cid) => {
                Span::styled("  ● Key Ready", theme::emerald_style())
            }
            Some(_) => Span::styled("  ○ Not set ([k] to connect)", theme::amber_bold()),
            None => Span::styled("  ● $0 Zero-Key", theme::emerald_style()),
        };

    right_lines.push(Line::from(""));
    right_lines.push(Line::from(Span::styled(
        "  ENGINE",
        Style::default()
            .fg(theme::MUTED)
            .add_modifier(Modifier::BOLD),
    )));
    right_lines.push(Line::from(vec![
        Span::styled("    Image [i]: ", theme::muted_style()),
        Span::styled(
            app.studio_image_provider.label(),
            Style::default()
                .fg(theme::PRIMARY)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(format!(" (~${:.3})", img_est.est_usd), theme::muted_style()),
        img_key_status,
    ]));
    right_lines.push(Line::from(vec![
        Span::styled("    Video [v]: ", theme::muted_style()),
        Span::styled(
            app.studio_video_provider.label(),
            Style::default().fg(theme::PRIMARY),
        ),
        Span::styled(
            format!(" (~${:.2}/5s)", vid_est.est_usd),
            theme::muted_style(),
        ),
    ]));
    right_lines.push(Line::from(""));
    right_lines.push(Line::from(vec![
        Span::styled(
            "  ACTIONS  ",
            Style::default()
                .fg(theme::MUTED)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            "[g] Gen  ",
            theme::emerald_style().add_modifier(Modifier::BOLD),
        ),
        Span::styled("[r] Shot  ", Style::default().fg(theme::PRIMARY)),
        Span::styled("[R] Build  ", theme::amber_bold()),
        Span::styled("[a] 16:9/9:16  ", Style::default().fg(theme::PRIMARY)),
        Span::styled("[d] Drip  ", theme::emerald_style()),
        Span::styled("[o] Open", theme::amber_bold()),
    ]));

    let right_block = Block::default()
        .borders(Borders::NONE)
        .padding(Padding::new(1, 2, 1, 0))
        .style(Style::default().bg(theme::BG));
    frame.render_widget(
        Paragraph::new(right_lines)
            .block(right_block)
            .wrap(Wrap { trim: false }),
        cols[1],
    );
    if let Some(img_area) = pending_raster_rect
        && let Some(cache) = app.studio_preview_cache.borrow_mut().as_mut()
    {
        frame.render_stateful_widget(
            ratatui_image::StatefulImage::default(),
            img_area,
            &mut cache.protocol,
        );
    }
}

fn render_studio_storyboard(frame: &mut Frame, app: &App, area: Rect) {
    let lines = vec![
        Line::from(vec![
            Span::styled("  5-STAGE VISUAL BIBLE PIPELINE  ", theme::amber_bold()),
            Span::styled(
                "storyboard.json · Commercial-Safe Only",
                theme::muted_style(),
            ),
        ]),
        Line::from(""),
        Line::from(vec![
            Span::styled(
                "  [1 Director] ",
                theme::emerald_style().add_modifier(Modifier::BOLD),
            ),
            Span::styled("→ ", theme::muted_style()),
            Span::styled(
                "[2 Visual Bible] ",
                theme::emerald_style().add_modifier(Modifier::BOLD),
            ),
            Span::styled("→ ", theme::muted_style()),
            Span::styled("[3 Keyframes ≥70] ", theme::amber_bold()),
            Span::styled("→ ", theme::muted_style()),
            Span::styled("[4 A/B-Roll] ", Style::default().fg(theme::PRIMARY)),
            Span::styled("→ ", theme::muted_style()),
            Span::styled("[5 FFmpeg MP4]", Style::default().fg(theme::PRIMARY)),
        ]),
        Line::from(""),
        Line::from(vec![
            Span::styled("  Stage 1  ", theme::amber_bold()),
            Span::styled(
                "Director Agent locks shot durations, camera moves, character IDs, TTS lines, and A-roll/B-roll.",
                Style::default().fg(theme::PRIMARY),
            ),
        ]),
        Line::from(vec![
            Span::styled("  Stage 2  ", theme::amber_bold()),
            Span::styled(
                "Freeze 1 Style Bible Frame + 3-View Character Turnaround Sheet + Scene Plates before shots.",
                Style::default().fg(theme::PRIMARY),
            ),
        ]),
        Line::from(vec![
            Span::styled("  Stage 3  ", theme::amber_bold()),
            Span::styled(
                "Condition every keyframe on [Style + Character + Scene]; Vision-LLM auto-regenerates < 70/100.",
                Style::default().fg(theme::PRIMARY),
            ),
        ]),
        Line::from(vec![
            Span::styled("  Stage 4  ", theme::amber_bold()),
            Span::styled(
                "A-roll -> I2V anchored on exact approved keyframe (frame 1); B-roll -> free ffmpeg Ken Burns.",
                Style::default().fg(theme::PRIMARY),
            ),
        ]),
        Line::from(vec![
            Span::styled("  Stage 5  ", theme::amber_bold()),
            Span::styled(
                "Assemble final MP4 (-movflags +faststart), audio & captions via external ffmpeg subprocess.",
                Style::default().fg(theme::PRIMARY),
            ),
        ]),
        Line::from(""),
        Line::from(vec![
            Span::styled("  Active Models: ", theme::muted_style()),
            Span::styled(app.studio_image_provider.label(), theme::emerald_style()),
            Span::styled("  ·  ", theme::muted_style()),
            Span::styled(
                app.studio_video_provider.label(),
                Style::default().fg(theme::PRIMARY),
            ),
        ]),
        Line::from(""),
        Line::from(vec![
            Span::styled("  [p] ", theme::amber_bold()),
            Span::styled(
                "Create 4-Scene Storyboard Plan   ",
                Style::default().fg(theme::PRIMARY),
            ),
            Span::styled("[3] ", theme::amber_bold()),
            Span::styled(
                "Configure API Keys & Colab GPU   ",
                Style::default().fg(theme::PRIMARY),
            ),
            Span::styled("or type `/videocreator <idea>` below", theme::muted_style()),
        ]),
    ];

    let block = Block::default()
        .borders(Borders::NONE)
        .padding(Padding::new(1, 2, 1, 0))
        .style(Style::default().bg(theme::BG));
    frame.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(Wrap { trim: false }),
        area,
    );
}

fn render_studio_keys_and_models(frame: &mut Frame, app: &App, area: Rect, focused: bool) {
    let mut lines = vec![
        Line::from(vec![
            Span::styled(
                "  PROVIDER                                       ",
                Style::default()
                    .fg(theme::MUTED)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "STATUS          ",
                Style::default()
                    .fg(theme::MUTED)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "KEY PAGE / AUTH",
                Style::default()
                    .fg(theme::MUTED)
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(Span::styled(
            "  ─────────────────────────────────────────────────────────────────────────────────────────",
            Style::default().fg(theme::BORDER),
        )),
    ];

    let cur = app
        .studio_key_cursor
        .min(quel_core::CLOUD_PROVIDER_SPECS.len().saturating_sub(1));

    for (idx, spec) in quel_core::CLOUD_PROVIDER_SPECS.iter().enumerate() {
        let sel = focused && idx == cur;
        let connected = app.connected_cloud_providers.contains(&spec.id);
        let row_style = if sel {
            Style::default()
                .fg(theme::AMBER)
                .bg(theme::SURFACE)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme::PRIMARY)
        };
        let status_span = if connected {
            Span::styled(
                "● Connected     ",
                theme::emerald_style().add_modifier(Modifier::BOLD),
            )
        } else {
            Span::styled("○ Not set       ", theme::muted_style())
        };
        lines.push(Line::from(vec![
            Span::styled(if sel { " ▸ " } else { "   " }, row_style),
            Span::styled(format!("{:<44} ", spec.label), row_style),
            status_span,
            Span::styled(spec.deep_link_url, theme::muted_style()),
        ]));
    }

    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        Span::styled("  [↑/↓] ", theme::amber_bold()),
        Span::styled("Select provider   ", Style::default().fg(theme::PRIMARY)),
        Span::styled(
            "[Enter] ",
            theme::emerald_style().add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            "Open Key Link + Masked Prompt Bar   ",
            Style::default().fg(theme::PRIMARY),
        ),
        Span::styled("[x] ", theme::coral_style()),
        Span::styled("Remove Key   ", Style::default().fg(theme::PRIMARY)),
        Span::styled("· All secrets stored in OS Keychain", theme::muted_style()),
    ]));

    let block = Block::default()
        .borders(Borders::NONE)
        .padding(Padding::new(1, 2, 1, 0))
        .style(Style::default().bg(theme::BG));
    frame.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(Wrap { trim: false }),
        area,
    );
}

/// Phase 4.3: /lab Screen (ModelCheck A/B Arena + Cost Router + quel-rea Explorer)
pub fn render_lab(frame: &mut Frame, app: &App, area: Rect, focused: bool) {
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Percentage(52), Constraint::Percentage(48)])
        .split(area);

    // ModelCheck A/B Arena
    let mut arena_lines = vec![
        Line::from(Span::styled(
            "  ModelCheck A/B Arena & Automatic Cost-Tier Router",
            theme::amber_bold(),
        )),
        Line::from(""),
    ];
    for m in &app.state.arena_matches {
        arena_lines.push(Line::from(Span::styled(
            format!("  Prompt: {}", m.prompt),
            Style::default()
                .fg(theme::PRIMARY)
                .add_modifier(Modifier::BOLD),
        )));
        arena_lines.push(Line::from(vec![
            Span::styled(format!("    A: {:<22} ", m.model_a), theme::emerald_style()),
            Span::styled(
                format!("{} · {}ms", m.cost_a, m.latency_a_ms),
                theme::muted_style(),
            ),
            Span::styled("   vs   ", theme::muted_style()),
            Span::styled(
                format!("B: {:<24} ", m.model_b),
                Style::default().fg(theme::AMBER),
            ),
            Span::styled(
                format!("{} · {}ms", m.cost_b, m.latency_b_ms),
                theme::muted_style(),
            ),
        ]));
        arena_lines.push(Line::from(Span::styled(
            format!("    Verdict: {}", m.verdict),
            theme::muted_style(),
        )));
        arena_lines.push(Line::from(""));
    }
    frame.render_widget(
        Paragraph::new(arena_lines)
            .block(theme::panel_block("ModelCheck Arena (/lab)", focused))
            .wrap(Wrap { trim: false }),
        rows[0],
    );

    // quel-rea Explorer (Observed / Inferred / Unknown)
    let mut rea_lines = vec![
        Line::from(Span::styled(
            "  quel-rea Evidence Explorer · Every claim tagged Observed / Inferred / Unknown",
            theme::muted_style(),
        )),
        Line::from(""),
    ];
    for node in &app.state.rea_nodes {
        let (badge, st) = match node.certainty {
            ReaCertainty::Observed => (
                "[OBSERVED]",
                theme::emerald_style().add_modifier(Modifier::BOLD),
            ),
            ReaCertainty::Inferred => ("[INFERRED]", theme::amber_bold()),
            ReaCertainty::Unknown => (
                "[UNKNOWN ]",
                theme::coral_style().add_modifier(Modifier::BOLD),
            ),
        };
        rea_lines.push(Line::from(vec![
            Span::styled(format!("  {badge} "), st),
            Span::styled(
                format!("{:<28} ", node.subject),
                Style::default()
                    .fg(theme::PRIMARY)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(&node.evidence, theme::muted_style()),
        ]));
    }
    frame.render_widget(
        Paragraph::new(rea_lines)
            .block(theme::panel_block("quel-rea Explorer", false))
            .wrap(Wrap { trim: false }),
        rows[1],
    );
}
