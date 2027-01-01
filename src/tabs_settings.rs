//! The settings: a row of sections and the cards of the chosen one. Shown in its own window
//! (gear button) and as a tab. A change applies at once and is saved.

use egui::{pos2, vec2, Color32, RichText, Sense, Ui};

use crate::brand;
use crate::icons::Icon;
use crate::settings::{self, UserSettings};
use crate::snapshot::AdapterInfo;
use crate::sources::{osd, startup};
use crate::tabs::{self, Tab, TabCtx, TabState};
use crate::theme::*;
use crate::widgets::*;
use crate::{tabs_alerts, tabs_training, tray, update_panel};

const SECTIONS: &[(&str, Icon)] = &[
    ("General", Icon::Gear),
    ("Look", Icon::Sliders),
    ("Layouts", Icon::Grid),
    ("Overlay", Icon::Fps),
    ("Readings", Icon::Pulse),
    ("Load monitoring", Icon::Brain),
    ("Alerts", Icon::Bell),
    ("Benchmarks", Icon::Gauge),
    ("Warnings", Icon::Thermo),
    ("Data", Icon::Database),
];

/// The sections of this PC: there is no overlay on Linux yet.
fn sections() -> impl Iterator<Item = (usize, &'static (&'static str, Icon))> {
    SECTIONS.iter().enumerate().filter(|(_, (name, _))| osd::AVAILABLE || *name != "Overlay")
}

/// What the settings remember between frames.
#[derive(Default)]
pub struct View {
    section: usize,
    /// "Starts with Windows" as last read from the registry, and when.
    start: Option<(bool, f64)>,
    start_error: Option<String>,
}

impl View {
    /// Goes to a section by its name on the row of sections.
    pub fn open(&mut self, name: &str) {
        self.section = SECTIONS.iter().position(|s| s.0 == name).unwrap_or(0);
    }
}

pub fn settings_panel(ui: &mut Ui, cx: &TabCtx, state: &mut TabState) {
    let before = state.settings.clone();
    let mut view = std::mem::take(&mut state.settings_view);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(5.0, 5.0);
        for (i, (name, icon)) in sections() {
            if pill_button(ui, Some(*icon), name, view.section == i, accent()).clicked() {
                view.section = i;
            }
        }
    });
    ui.add_space(8.0);
    let section = SECTIONS.get(view.section).map(|s| s.0).unwrap_or("");
    let cards = match section {
        "Benchmarks" | "Warnings" => 1,
        "Readings" | "Load monitoring" | "Data" => 2,
        _ => 3,
    };
    let columns = flow_columns(ui.available_width()).min(cards);
    {
        let mut flow = Flow::new(ui, columns).plain();
        match section {
            "Look" => look(&mut flow, state),
            "Layouts" => layouts(&mut flow, state),
            "Overlay" => overlay(&mut flow, cx, state),
            "Readings" => readings(&mut flow, cx, state),
            "Load monitoring" => {
                tabs_training::finish_card(&mut flow, cx, state);
                tabs_training::tracker_card(&mut flow, state);
            }
            "Alerts" => {
                let mut alerts = std::mem::take(&mut state.alerts);
                tabs_alerts::rules_card(&mut flow, state);
                tabs_alerts::this_pc_card(&mut flow, cx, state);
                tabs_alerts::phone_card(&mut flow, cx, state, &mut alerts);
                state.alerts = alerts;
            }
            "Benchmarks" => benchmarks(&mut flow, cx, state),
            "Warnings" => limits(&mut flow, state),
            "Data" => data(&mut flow, cx, state),
            _ => general(&mut flow, cx, state, &mut view),
        }
    }
    state.settings_view = view;
    if state.settings != before {
        state.actions.settings_changed = true;
    }
}

/// Small heading between the lines of a card.
fn heading(ui: &mut Ui, text: &str) {
    ui.add_space(4.0);
    ui.label(RichText::new(text).size(9.5).color(accent()));
}

// ---- general --------------------------------------------------------------------------------

fn general(flow: &mut Flow, cx: &TabCtx, state: &mut TabState, view: &mut View) {
    let limit = tray::AVAILABLE && crate::charge_card::offered(cx, state);
    flow.card(|ui| start_and_close(ui, &mut state.settings, view, limit));
    flow.card(|ui| match update_panel::card(ui, &mut state.settings) {
        Some(update_panel::Wish::Update) => state.actions.open_update = true,
        Some(update_panel::Wish::Notes) => state.actions.open_notes = true,
        None => {}
    });
    flow.card(|ui| {
        let st = &mut state.settings;
        section_icon(ui, Icon::Pulse, "READINGS AND MOVEMENT", None);
        let chosen = match st.interval_ms {
            500 => "500",
            1000 => "1000",
            2000 => "2000",
            5000 => "5000",
            _ => "",
        };
        let speeds = [("500", "\u{bd} s", "Quick changes show at once"), ("1000", "1 s", ""), ("2000", "2 s", ""), ("5000", "5 s", "Lightest")];
        if let Some(key) = choice_field(ui, "New readings every", "", chosen, &speeds) {
            st.interval_ms = key.parse().unwrap_or(1000);
        }
        let mut seconds = st.interval_ms as f32 / 1000.0;
        if slider_row(ui, "Any other time", "Programs and GPU engines are read every 2 s, slow values every 10 s", &mut seconds, 0.25..=10.0, 0.25, " s") {
            st.interval_ms = (seconds * 1000.0).round() as u64;
        }
        switch_row(ui, &mut st.animations, "Movement", "Gauges, flow lines and bars move; without it the window draws about once per second");
        if st.animations {
            let rates = [("6", "6", "Lightest"), ("12", "12", "Standard"), ("20", "20", ""), ("30", "30", ""), ("60", "60", "Smoothest, costs the most")];
            let text = "Fewer are lighter. A window in the background draws a third of that; the widget has its own rate.";
            if let Some(key) = choice_field(ui, "Pictures per second", text, &st.anim_fps.to_string(), &rates) {
                st.anim_fps = key.parse().unwrap_or(12);
            }
        }
        heading(ui, "WHAT PULSE ITSELF COSTS NOW");
        let own = cx.snap.processes.iter().find(|p| p.pid == std::process::id());
        let tiles = [
            (own.map(|p| format!("{:.1} %", p.cpu_pct)).unwrap_or_else(dash), "processor", brand::processor(), here!("Share of the whole processor, as in Task Manager").to_owned()),
            (own.map(|p| fmt_mib(p.ws_private)).unwrap_or_else(dash), "memory", PURPLE, "Memory only Pulse uses".to_owned()),
            (format!("{:.0} ms", cx.snap.sample_ms), "per reading", GREEN, "How long the last reading took".to_owned()),
        ];
        number_tiles(ui, 96.0, &tiles);
    });
    flow.card(|ui| {
        let TabState { settings: st, actions, .. } = state;
        section_icon(ui, Icon::Grid, "WINDOWS OF PULSE", None);
        small(ui, "Change the main window, or show one of the small ones. All of them can be open at the same time.");
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            for (key, label, hint) in [
                ("full", "Window", "Tiles on top, tabs under them"),
                ("dashboard", "Full screen", "F11"),
                ("board", "Board", "Your own tiles as the main window"),
                ("bar", "Bar", "A flat strip of tiles"),
            ] {
                if ghost_button(ui, None, label, accent()).on_hover_text(hint).clicked() {
                    actions.go_mode = Some(key);
                }
            }
            if ghost_button(ui, Some(Icon::Grid), if st.widget_visible { "Hide the widget" } else { "Show the widget" }, accent()).clicked() {
                actions.toggle_widget = true;
            }
            if osd::AVAILABLE && ghost_button(ui, Some(Icon::Fps), if st.overlay_visible { "Hide the overlay" } else { "Show the overlay" }, accent()).clicked() {
                actions.toggle_overlay = true;
            }
        });
        heading(ui, "KEYS");
        let keys = [
            ("F11", "full screen on and off"),
            ("Esc", "leaves the full screen"),
            ("Ctrl + Shift + O", "game overlay, from any program"),
            ("Ctrl + Win + B", "charge limit on and off, from any program"),
            ("Double-click on the title", "largest window and back"),
            ("Pencil in the title", "move, add and remove tiles"),
        ];
        let there = |text: &str| (osd::AVAILABLE || !text.contains("overlay")) && ((limit && st.charge_keys) || !text.contains("charge limit"));
        for (key, text) in keys.into_iter().filter(|(_, text)| there(text)) {
            ui.horizontal(|ui| {
                let left = ui.cursor().left();
                ui.label(RichText::new(key).size(11.0).color(TEXT()));
                ui.add_space((left + 150.0 - ui.cursor().left()).max(4.0));
                ui.label(RichText::new(text).size(11.0).color(MUTED()));
            });
        }
    });
}

/// How Pulse starts and what the close button does.
fn start_and_close(ui: &mut Ui, st: &mut UserSettings, view: &mut View, limit: bool) {
    section_icon(ui, Icon::Power, "START AND CLOSE", None);
    let now = ui.input(|i| i.time);
    if view.start.is_none_or(|(_, read)| now - read > 5.0) {
        view.start = Some((startup::own_start(), now));
    }
    let mut with_windows = view.start.is_some_and(|(on, _)| on);
    let (title, text) = if tray::AVAILABLE {
        ("Start with Windows", "Next to the clock, without a window: load monitoring, alerts and history run from the start")
    } else {
        ("Start with the desktop", "In the task bar, or with only the widget: load monitoring, alerts and history run from the start")
    };
    if switch_row(ui, &mut with_windows, title, text) {
        view.start_error = startup::set_own_start(with_windows).err();
        view.start = Some((startup::own_start(), now));
        if with_windows {
            st.tray_icon = true;
        }
    }
    if let Some(error) = &view.start_error {
        ui.label(RichText::new(error).size(10.5).color(RED));
    }
    if crate::words::CAN_RAISE {
        let text = "For games' FPS and the data use of each app. Windows asks at every start; a start with Windows stays without it.";
        switch_row(ui, &mut st.start_admin, "Always open as administrator", text);
    }
    let modes = [
        ("full", "Window", ""),
        ("dashboard", "Full screen", ""),
        ("board", "Board", "Your own tiles as the main window"),
        ("bar", "Bar", "A flat strip of tiles"),
    ];
    if let Some(key) = choice_field(ui, "Opens as", "", &st.start_mode, &modes) {
        st.start_mode = key.to_owned();
    }
    switch_row(ui, &mut st.remember_position, "Same place as last time", "Position and size of the window");
    ui.add_space(4.0);
    let closing = [
        ("ask", "Ask me", ""),
        if tray::AVAILABLE { ("tray", "Hide next to the clock", "The window goes, Pulse keeps watching") } else { ("tray", "Minimise it", "The window goes, Pulse keeps watching") },
        ("widget", "Keep the widget", "The window goes, the widget stays on the desktop"),
        ("close", "Close Pulse", ""),
    ];
    if let Some(key) = choice_field(ui, "The close button", "Hidden, or with only the widget on screen, Pulse reads much less and is at its lightest.", &st.close_action, &closing) {
        st.close_action = key.to_owned();
        if key == "tray" {
            st.tray_icon = true;
        }
    }
    ui.add_space(4.0);
    if tray::AVAILABLE {
        switch_row(ui, &mut st.tray_icon, "Icon next to the clock", "A click opens Pulse, a right click the menu");
    }
    if tray::AVAILABLE && st.tray_icon {
        let numbers = [
            ("gpu", "GPU load", ""),
            ("vram", "GPU memory", ""),
            ("temp", "GPU heat", ""),
            ("cpu", "Processor", ""),
            ("ram", "Memory", ""),
            ("logo", "No number", ""),
        ];
        if let Some(key) = choice_field(ui, "It shows", "", &st.tray_value, &numbers) {
            st.tray_value = key.to_owned();
        }
    }
    if limit {
        crate::charge_card::icon_rows(ui, st);
    }
    switch_row(ui, &mut st.always_on_top, "Always on top", "The main window stays above all others");
}

// ---- look -----------------------------------------------------------------------------------

fn look(flow: &mut Flow, state: &mut TabState) {
    let st = &mut state.settings;
    flow.card(|ui| {
        section_icon(ui, Icon::Sliders, "COLOURS", None);
        let system = if cfg!(windows) { ("system", "Like Windows", "Changes together with the Windows colour mode") } else { ("system", "Like the desktop", "Changes together with the colours of the desktop") };
        let themes = [("dark", "Dark", ""), ("light", "Light", ""), system];
        if let Some(key) = choice_field(ui, "Theme", "", &st.theme, &themes) {
            st.theme = key.to_owned();
        }
        ui.add_space(4.0);
        ui.label(RichText::new("Accent colour").size(12.0).color(TEXT()));
        accent_row(ui, st);
        ui.add_space(4.0);
        switch_row(ui, &mut st.texture, "Fine dots on the cards", "In the dark theme");
    });
    flow.card(|ui| {
        section_icon(ui, Icon::Grid, "SIZE AND CONTENT", None);
        slider_row(ui, "Size of everything", "", &mut st.ui_scale, 0.7..=2.0, 0.05, " \u{d7}");
        let columns = [("0", "By width", "As many as fit"), ("1", "1", ""), ("2", "2", ""), ("3", "3", ""), ("4", "4", "")];
        if let Some(key) = choice_field(ui, "Cards side by side", "A fixed number keeps every card in its place while the window changes size.", &st.overview_columns.to_string(), &columns) {
            st.overview_columns = key.parse().unwrap_or(0);
        }
        switch_row(ui, &mut st.show_flow, "Energy flow picture", "Where the power goes, on the overview");
        switch_row(ui, &mut st.show_3d, "Component cards", "Processor, memory, graphics and drives as pictures with values");
    });
    flow.card(|ui| {
        section_icon(ui, Icon::Gauge, "UNITS", None);
        if let Some(key) = choice_field(ui, "Temperature", "", if st.fahrenheit { "f" } else { "c" }, &[("c", "\u{b0}C", ""), ("f", "\u{b0}F", "")]) {
            st.fahrenheit = key == "f";
        }
        let rates = [("bits", "Mb/s", "As internet providers write it"), ("bytes", "MB/s", "As browsers show downloads; eight times smaller")];
        if let Some(key) = choice_field(ui, "Network speed", "", if st.bits_per_second { "bits" } else { "bytes" }, &rates) {
            st.bits_per_second = key == "bits";
        }
    });
}

/// The ready colours and the picker for any other.
fn accent_row(ui: &mut Ui, st: &mut UserSettings) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        for (i, (name, rgb)) in settings::ACCENTS.iter().enumerate() {
            let color = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
            let (rect, response) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::click());
            let response = named(response, name);
            ui.painter().circle_filled(rect.center(), if response.hovered() { 10.0 } else { 9.0 }, color);
            if st.accent == i {
                ui.painter().circle_stroke(rect.center(), 11.5, stroke(1.5, TEXT()));
            }
            if response.clicked() {
                st.accent = i;
            }
            response.on_hover_text(*name).on_hover_cursor(egui::CursorIcon::PointingHand);
        }
        ui.add_space(8.0);
        let custom = st.accent >= settings::ACCENTS.len();
        let mut rgb = st.accent_rgb;
        let picker = ui.color_edit_button_srgb(&mut rgb).on_hover_text("Any other colour");
        if picker.changed() || (picker.clicked() && !custom) {
            st.accent_rgb = rgb;
            st.accent = settings::ACCENTS.len();
        }
        let text = if custom { format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]) } else { "any other colour".to_owned() };
        ui.label(RichText::new(text).size(10.5).color(if custom { TEXT() } else { DIM() }));
    });
}

// ---- layouts --------------------------------------------------------------------------------

fn layouts(flow: &mut Flow, state: &mut TabState) {
    let TabState { settings: st, actions, .. } = state;
    flow.card(|ui| {
        section_icon(ui, Icon::Grid, "TILES ON TOP OF THE WINDOW", None);
        for (key, label) in settings::CHIP_KEYS.iter().filter(|(key, _)| settings::measured(key)) {
            let mut on = st.chip_on(key);
            if switch_row(ui, &mut on, label, "") {
                settings::toggle(&mut st.chips, key, on);
            }
        }
        let mut count = st.top_n as f32;
        if slider_row(ui, "Programs in the lists of heavy users", "", &mut count, 3.0..=15.0, 1.0, "") {
            st.top_n = count.round() as usize;
        }
    });
    flow.card(|ui| {
        section_icon(ui, Icon::Fps, "YOUR OWN ARRANGEMENT", None);
        small(ui, "The widget, the bar and the full-screen dashboard are grids of tiles. Open one with its button: drag a tile to move it, pull its corner to size it, press + to add more. Tiles snap to the grid.");
        for (mode, name, layout, look) in [
            ("board", "Widget and board", &mut st.board_widget, Icon::Grid),
            ("bar", "Bar", &mut st.board_bar, Icon::List),
            ("dashboard", "Full-screen dashboard", &mut st.board_dash, Icon::Windows),
        ] {
            let tiles = if layout.is_empty() { "as delivered".to_owned() } else { format!("your own, {} tiles", crate::board::parse(layout).len()) };
            field_row(ui, name, |ui| {
                if ghost_button(ui, Some(look), "Arrange", accent()).clicked() {
                    actions.go_mode = Some(mode);
                    actions.edit_layout = true;
                }
                if !layout.is_empty() && sure_button(ui, Icon::Refresh, "Reset", "Sure?") {
                    layout.clear();
                    if mode == "bar" {
                        (st.bar_w, st.bar_h) = (0.0, 0.0);
                    }
                }
                ui.label(RichText::new(tiles).size(10.5).color(DIM()));
            });
        }
        slider_row(ui, "Size of a grid cell", "On the board window", &mut st.board_cell, 56.0..=140.0, 2.0, " pt");
    });
    flow.card(|ui| {
        section(ui, "WIDGET WINDOW", None);
        let rates = [("10", "10", "Lightest"), ("20", "20", ""), ("30", "30", "Standard"), ("60", "60", "Smoothest, costs the most")];
        let text = "How smoothly it moves. It stands still while a full-screen game covers its screen.";
        if let Some(key) = choice_field(ui, "Pictures per second", text, &st.widget_fps.to_string(), &rates) {
            st.widget_fps = key.parse().unwrap_or(30);
        }
        let mut percent = st.widget_opacity * 100.0;
        if slider_row(ui, "How solid it is", "Less lets the desktop shine through", &mut percent, 20.0..=100.0, 5.0, " %") {
            st.widget_opacity = percent / 100.0;
        }
        switch_row(ui, &mut st.widget_on_top, "Stays on top", "Above other windows; also the pin on the widget itself");
        let mut rgb = st.widget_bg;
        switch_row_with(ui, &mut st.widget_bg_custom, "Own background colour", "", "", 60.0, |ui| {
            ui.color_edit_button_srgb(&mut rgb);
        });
        st.widget_bg = rgb;
        let label = if st.widget_visible { "Hide the widget" } else { "Show the widget" };
        if ghost_button(ui, Some(Icon::Grid), label, accent()).clicked() {
            actions.toggle_widget = true;
        }
    });
}

// ---- overlay --------------------------------------------------------------------------------

fn overlay(flow: &mut Flow, cx: &TabCtx, state: &mut TabState) {
    let TabState { settings: st, actions, .. } = state;
    flow.card(|ui| {
        section_icon(ui, Icon::Fps, "GAME OVERLAY", Some("Ctrl + Shift + O"));
        let mut shown = st.overlay_visible;
        if switch_row(ui, &mut shown, "Show the overlay", "Over windowed, borderless and normal full-screen games") {
            actions.toggle_overlay = true;
        }
        ui.add_space(4.0);
        ui.label(RichText::new("Place: click a field of the screen").size(12.0).color(TEXT()));
        crate::overlay::anchor_picker(ui, st, cx.monitor, cx.snap, cx.utc_offset);
        slider_row(ui, "From the side", "", &mut st.overlay_dx, 0.0..=800.0, 2.0, " px");
        slider_row(ui, "From the top or bottom", "", &mut st.overlay_dy, 0.0..=800.0, 2.0, " px");
        match st.overlay_custom {
            Some((x, y)) => {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(format!("Placed by hand at {x:.0}, {y:.0}")).size(10.5).color(accent()));
                    if ghost_button(ui, Some(Icon::Close), "Back to the field", MUTED()).clicked() {
                        st.overlay_custom = None;
                    }
                });
            }
            None => small(ui, "Any other place: switch off \"Mouse goes through\" and drag the overlay itself."),
        }
    });
    flow.card(|ui| {
        section_icon(ui, Icon::Sliders, "CONTENT AND LOOK", None);
        for (key, label) in settings::OVERLAY_ITEMS {
            let mut on = st.overlay_on(key);
            if switch_row(ui, &mut on, label, "") {
                settings::toggle(&mut st.overlay_items, key, on);
            }
            if *key == "fps" && on {
                switch_row(ui, &mut st.overlay_all_fps, "One line per watched program", "For the programs ticked on the FPS page. Off: only the main one.");
            }
        }
        ui.add_space(4.0);
        slider_row(ui, "Size", "", &mut st.overlay_scale, 0.7..=2.5, 0.1, " \u{d7}");
        let mut percent = st.overlay_opacity * 100.0;
        if slider_row(ui, "How solid the background is", "The text itself always stays solid", &mut percent, 20.0..=100.0, 5.0, " %") {
            st.overlay_opacity = percent / 100.0;
        }
        switch_row(ui, &mut st.overlay_click_through, "Mouse goes through", "Clicks reach the game. Off: the overlay can be dragged.");
    });
    flow.card(|ui| {
        section_icon(ui, Icon::Fps, "PREVIEW", Some("live, real size"));
        crate::overlay::preview(ui, st, cx.snap, cx.utc_offset);
    });
    flow.card(|ui| {
        section_icon(ui, Icon::Expand, "OVER FULL-SCREEN GAMES", None);
        crate::overlay::over_games(ui, st);
    });
}

// ---- readings -------------------------------------------------------------------------------

fn readings(flow: &mut Flow, cx: &TabCtx, state: &mut TabState) {
    // both come from the event tracing of Windows
    if !crate::sources::etw::AVAILABLE {
        return more_readings(flow, state);
    }
    flow.card(|ui| {
        section_icon(ui, Icon::Fps, "FPS AND DATA USE PER APP", None);
        tabs::fps_controls(ui, cx, state);
        crate::tabs_fps::watched_pills(ui, state);
        small(ui, "One switch for both: the frames of every game and how much each program sends and receives.");
        let st = &mut state.settings;
        switch_row(ui, &mut st.fps_log, "Keep a history of your games", "Every session with its frame rate, lows, temperatures and curve. It stands on the FPS page, under History");
        left_out(ui, "Not written down; a click brings it back", &mut st.fps_not);
    });
    more_readings(flow, state);
}

fn more_readings(flow: &mut Flow, state: &mut TabState) {
    let st = &mut state.settings;
    flow.card(|ui| {
        section(ui, "INTERNET CHECK", None);
        switch_row(ui, &mut st.ping_enabled, "Measure the connection", "One tiny packet per second to the internet and to your router: ping, jitter, lost packets. While the world map is open, now and then one to the servers on it");
        if st.ping_enabled {
            field_row(ui, "Asks", |ui| {
                ui.add(egui::TextEdit::singleline(&mut st.ping_target).desired_width(150.0).hint_text(hint("1.1.1.1 or a name")));
            });
            let hosts = [("1.1.1.1", "Cloudflare", "1.1.1.1"), ("8.8.8.8", "Google", "8.8.8.8"), ("9.9.9.9", "Quad9", "9.9.9.9")];
            if let Some(host) = choices(ui, &st.ping_target, &hosts, &[]) {
                st.ping_target = host.to_owned();
            }
        }
    });
    flow.card(|ui| {
        section(ui, "HISTORY", None);
        switch_row(ui, &mut st.save_history, "Keep the last 24 hours", "The graphs go on after a restart, and the last seconds before a crash are kept too");
        switch_row(ui, &mut st.long_history, "Keep a longer history", "One small line every 10 minutes: average, lowest and highest of each value");
        if st.long_history {
            let days = [("30", "30 days", ""), ("90", "90 days", ""), ("180", "Half a year", ""), ("365", "One year", "About 10 MB")];
            if let Some(key) = choice_field(ui, "For", "", &st.long_history_days.to_string(), &days) {
                st.long_history_days = key.parse().unwrap_or(90);
            }
        }
    });
}

// ---- benchmarks -----------------------------------------------------------------------------

fn benchmarks(flow: &mut Flow, cx: &TabCtx, state: &mut TabState) {
    let st = &mut state.settings;
    flow.card(|ui| {
        section_icon(ui, Icon::Chip, "PROCESSOR AND MEMORY", None);
        let mut seconds = st.bench_pi_seconds as f32;
        if slider_row(ui, "Digits of \u{3c0}: time per run", "", &mut seconds, 3.0..=120.0, 1.0, " s") {
            st.bench_pi_seconds = seconds.round() as u64;
        }
        let all = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
        let mut threads = if st.bench_threads == 0 { all as f32 } else { st.bench_threads as f32 };
        if slider_row(ui, "Threads", "All of them unless you choose fewer", &mut threads, 1.0..=all as f32, 1.0, "") {
            let threads = threads.round() as usize;
            st.bench_threads = if threads >= all { 0 } else { threads };
        }
        let physical = cx.info.specs.topology.physical_cores.max(1);
        small(ui, &format!("This processor has {physical} cores and {all} threads."));
    });
    flow.card(|ui| {
        section_icon(ui, Icon::Gauge, "GRAPHICS", None);
        if cfg!(windows) {
            slider_row(ui, "Time per test", "", &mut st.bench_gpu_seconds, 1.0..=8.0, 0.5, " s");
            small(ui, "The scenes take a little more than twice as long. Longer runs give steadier numbers; the card is never pushed past its own limits.");
        }
        switch_row(ui, &mut st.bench_show, "Show the scenes large", "They open by themselves when a test of the processor or the graphics card begins.");
    });
    flow.card(|ui| {
        section_icon(ui, Icon::Disk, "DRIVE", None);
        let sizes = [("50", "50 MB", ""), ("100", "100 MB", ""), ("250", "250 MB", ""), ("500", "500 MB", "")];
        if let Some(key) = choice_field(ui, "Size of the test file", "", &st.bench_file_mb.to_string(), &sizes) {
            st.bench_file_mb = key.parse().unwrap_or(50);
        }
        let volumes = crate::benchmarks::storage::volumes_cached();
        field_row(ui, "Drive to test", |ui| {
            const FIRST: &str = if cfg!(windows) { "Windows drive" } else { "Drive with your folders" };
            let current = if st.bench_volume.is_empty() { FIRST.to_owned() } else { st.bench_volume.clone() };
            egui::ComboBox::from_id_salt("bench_volume_setting").selected_text(current).show_ui(ui, |ui| {
                ui.selectable_value(&mut st.bench_volume, String::new(), FIRST);
                for v in &volumes {
                    ui.selectable_value(&mut st.bench_volume, v.letter.clone(), format!("{} {} \u{b7} {} free", v.letter, v.label, fmt_gib(v.free)));
                }
            });
        });
        small(ui, "The file is written once, read back and deleted.");
    });
    flow.card(|ui| {
        section_icon(ui, Icon::Globe, "NETWORK", None);
        let mut seconds = st.bench_net_seconds as f32;
        if slider_row(ui, "Time per direction", "The internet test moves as much data as the line carries in this time; choose less on a paid mobile connection", &mut seconds, 3.0..=30.0, 1.0, " s") {
            st.bench_net_seconds = seconds.round() as u64;
        }
        let mut streams = st.bench_down_streams as f32;
        if slider_row(ui, "Download connections", "", &mut streams, 1.0..=8.0, 1.0, "") {
            st.bench_down_streams = streams.round() as usize;
        }
        let mut streams = st.bench_up_streams as f32;
        if slider_row(ui, "Upload connections", "", &mut streams, 1.0..=4.0, 1.0, "") {
            st.bench_up_streams = streams.round() as usize;
        }
        field_row(ui, "Adapter", |ui| {
            let usable: Vec<&AdapterInfo> = cx.snap.adapters.iter().filter(|a| a.up && a.kind != "loopback" && a.addresses.iter().any(|ip| ip.is_ipv4())).collect();
            let automatic = "Automatic";
            let current = if st.bench_adapter.is_empty() { automatic.to_owned() } else { st.bench_adapter.clone() };
            egui::ComboBox::from_id_salt("bench_adapter_setting").width(200.0).selected_text(current).show_ui(ui, |ui| {
                ui.selectable_value(&mut st.bench_adapter, String::new(), automatic);
                for a in &usable {
                    ui.selectable_value(&mut st.bench_adapter, a.name.clone(), format!("{} ({})", a.name, a.kind));
                }
            });
        });
    });
    flow.card(|ui| {
        section_icon(ui, Icon::Info, "GOOD TO KNOW", None);
        let skipped = st.bench_skip.split(',').filter(|k| !k.trim().is_empty()).count();
        let off = if skipped > 0 { format!(" {skipped} are switched off right now.") } else { String::new() };
        small(ui, &format!("Every test is short and limited in size, so nothing is worn out or overheated. Which tests run is chosen on the Benchmarks tab.{off}"));
        ui.add_space(4.0);
        if sure_button(ui, Icon::Refresh, "Back to the standard values", "Really reset them?") {
            let d = UserSettings::default();
            st.bench_pi_seconds = d.bench_pi_seconds;
            st.bench_gpu_seconds = d.bench_gpu_seconds;
            st.bench_show = d.bench_show;
            st.bench_file_mb = d.bench_file_mb;
            st.bench_net_seconds = d.bench_net_seconds;
            st.bench_down_streams = d.bench_down_streams;
            st.bench_up_streams = d.bench_up_streams;
            st.bench_threads = d.bench_threads;
            st.bench_volume.clear();
            st.bench_skip.clear();
            st.bench_adapter.clear();
        }
    });
}

// ---- limits ---------------------------------------------------------------------------------

fn limits(flow: &mut Flow, state: &mut TabState) {
    let t = &mut state.settings.thresholds;
    flow.card(|ui| {
        section_icon(ui, Icon::Card, "GRAPHICS", None);
        slider_row(ui, "Hot from", "", &mut t.gpu_hot_c, 60.0..=100.0, 1.0, " \u{b0}C");
        slider_row(ui, "GPU memory full from", "", &mut t.gpu_vram_warn_pct, 50.0..=99.0, 1.0, " %");
        slider_row(ui, "Waiting for data below", "A job that keeps the GPU under this load is held up by something else", &mut t.gpu_starved_util_pct, 10.0..=80.0, 1.0, " %");
    });
    flow.card(|ui| {
        section_icon(ui, Icon::Gauge, "PROCESSOR", None);
        slider_row(ui, "Hot from", "", &mut t.cpu_hot_c, 60.0..=100.0, 1.0, " \u{b0}C");
        slider_row(ui, "Busy from", "", &mut t.cpu_saturated_pct, 50.0..=100.0, 1.0, " %");
        slider_row(ui, "Driver work from", "Time spent on interrupts and drivers. High values point to a driver or a device with a fault", &mut t.cpu_irq_dpc_pct, 2.0..=50.0, 1.0, " %");
    });
    flow.card(|ui| {
        section_icon(ui, Icon::Ram, "MEMORY", None);
        slider_row(ui, "Nearly full from", "", &mut t.mem_warn_pct, 50.0..=99.0, 1.0, " %");
        slider_row(ui, "Commit nearly full from", here!("Memory promised to programs, including the page file"), &mut t.commit_warn_pct, 50.0..=99.0, 1.0, " %");
        slider_row(ui, "Heavy paging from", "Pages read back from the disk per second", &mut t.hard_faults_ps, 20.0..=2000.0, 10.0, " /s");
        slider_row(ui, "Leak suspected from", "Growth of one program within ten minutes", &mut t.leak_mb_per_10min, 64.0..=4096.0, 16.0, " MB");
    });
    flow.card(|ui| {
        section_icon(ui, Icon::Disk, "DRIVES", None);
        slider_row(ui, "Slow answer from", "", &mut t.disk_latency_ms, 5.0..=200.0, 1.0, " ms");
        slider_row(ui, "Little space below", "", &mut t.volume_free_warn_pct, 2.0..=30.0, 1.0, " %");
        slider_row(ui, "SSD worn from", "", &mut t.ssd_wear_warn_pct, 50.0..=100.0, 1.0, " %");
    });
    flow.card(|ui| {
        section_icon(ui, Icon::Battery, "BATTERY AND GAMES", None);
        slider_row(ui, "Battery worn below", "What a full charge still holds, compared with new", &mut t.battery_health_warn_pct, 30.0..=90.0, 1.0, " %");
        let mut frames = t.fps_stutters as f32;
        if slider_row(ui, "Stutters from", "Late frames of a game within one minute", &mut frames, 1.0..=60.0, 1.0, " per minute") {
            t.fps_stutters = frames.round() as u32;
        }
    });
    flow.card(|ui| {
        section_icon(ui, Icon::Info, "WHAT THESE DO", None);
        small(ui, "From these values on, the Diagnosis tab and the counter at the bottom left report a finding. Messages on the screen and on the phone have their own limits under Alerts.");
        ui.add_space(4.0);
        if sure_button(ui, Icon::Refresh, "Back to the standard values", "Really reset them?") {
            *t = settings::Thresholds::default();
        }
    });
}

// ---- data -----------------------------------------------------------------------------------

fn data(flow: &mut Flow, cx: &TabCtx, state: &mut TabState) {
    flow.card(|ui| {
        section(ui, "DATA", None);
        ui.add(egui::Label::new(RichText::new(settings::data_dir().display().to_string()).size(11.5).color(TEXT())).wrap());
        small(
            ui,
            if settings::is_portable() {
                here!("Everything Pulse remembers is in this folder next to Pulse.exe. Move or copy the two together to any PC; delete the folder to start fresh.")
            } else {
                here!("The folder next to Pulse.exe cannot be written, so everything is kept in this user's AppData.")
            },
        );
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            if ghost_button(ui, Some(Icon::Folder), "Open the folder", accent()).clicked() {
                state.actions.open_data_folder = true;
            }
            if ghost_button(ui, Some(Icon::Doc), "Write a system report", accent()).on_hover_text("All values and findings of this moment as a text file").clicked() {
                match crate::report::system_text(cx.snap, cx.info, cx.utc_offset) {
                    Ok(path) => {
                        state.actions.open_data_folder = true;
                        state.sys_report = Some(format!("Saved: {}", path.display()));
                    }
                    Err(e) => state.sys_report = Some(format!("The report could not be written: {e}")),
                }
            }
            if sure_button(ui, Icon::Trash, "Empty the 24 h history", "Really empty it?") {
                state.actions.clear_history = true;
            }
            if sure_button(ui, Icon::Trash, "Delete the long history", "Really delete it?") {
                state.sys_report = Some(match crate::longterm::clear() {
                    Ok(()) => "The long history starts again from now.".to_owned(),
                    Err(e) => format!("The long history could not be deleted: {e}"),
                });
            }
            if sure_button(ui, Icon::Refresh, "Reset all settings", "Really reset everything?") {
                state.actions.reset_settings = true;
            }
        });
        if let Some(message) = &state.sys_report {
            small(ui, message);
        }
        let slots = cx.shared.lock().map(|s| s.history.slot_count()).unwrap_or(0);
        small(ui, &format!("{slots} points of history in memory \u{b7} a reading every {} ms", cx.interval_ms));
    });
    flow.card(|ui| {
        section_icon(ui, Icon::Data, "DATA USAGE", None);
        let st = &mut state.settings;
        switch_row(ui, &mut st.data_on, "Keep how much was downloaded and uploaded", "By the hour, the network and the program. It stays on this PC.");
        let ages = [("60", "2 months", ""), ("400", "1 year", ""), ("800", "2 years", ""), ("4000", "Always", "")];
        if let Some(key) = choice_field(ui, "Keep the days for", "", &st.data_days.to_string(), &ages) {
            st.data_days = key.parse().unwrap_or(800);
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            if ghost_button(ui, Some(Icon::Data), "Open the page", accent()).clicked() {
                state.actions.open_tab = Some(Tab::Data);
            }
            if sure_button(ui, Icon::Trash, "Delete the days before today", "Really delete them?") {
                crate::datause::delete_all(crate::when::day_number(cx.snap.t_unix, cx.utc_offset));
            }
        });
    });
    #[cfg(windows)]
    flow.card(|ui| {
        if crate::tabs_trail::settings_card(ui, &mut state.settings) {
            state.privacy.show("trail");
            state.actions.open_tab = Some(Tab::Privacy);
        }
    });
    flow.card(|ui| {
        section_icon(ui, Icon::Pulse, "ABOUT", None);
        ui.label(RichText::new(format!("Pulse {}", env!("CARGO_PKG_VERSION"))).size(16.0).strong().color(TEXT()));
        small(ui, here!("Written in Rust. Every value is measured on this PC: Windows performance counters, graphics driver (NVML, DXGI), event tracing, battery and drive controllers, firmware tables."));
        ui.add_space(2.0);
        small(ui, "Pulse sends nothing about you or this PC. The internet check, the world map, looking for new versions, the internet benchmark and the messages to your phone use the network, each of them only if you want it.");
        ui.add_space(4.0);
        let pulse = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover()).0;
        heartbeat(ui, pulse);
        if ghost_button(ui, Some(Icon::Shield), "How this PC is doing", accent()).clicked() {
            state.actions.open_tab = Some(Tab::Reliability);
        }
    });
}

/// The line of the logo running through the card.
fn heartbeat(ui: &Ui, rect: egui::Rect) {
    let phase = if animations() { ui.input(|i| i.time).fract() as f32 } else { 0.6 };
    let shape = |t: f32| -> f32 {
        // flat, small bump, sharp peak, dip, flat
        let bump = |centre: f32, width: f32, height: f32| height * (-((t - centre) / width).powi(2)).exp();
        bump(0.35, 0.03, 0.18) + bump(0.48, 0.012, 1.0) - bump(0.52, 0.014, 0.45) + bump(0.66, 0.04, 0.22)
    };
    let count = (rect.width() / 2.0).max(8.0) as usize;
    let beats = (rect.width() / 180.0).max(1.0);
    let base = rect.bottom() - 12.0;
    let mut last = None;
    for i in 0..=count {
        let along = i as f32 / count as f32;
        let point = pos2(rect.left() + rect.width() * along, base - shape((along * beats).fract()) * 18.0);
        // bright behind the running point, fading out
        let behind = (phase - along).rem_euclid(1.0);
        let light = (1.0 - behind * 1.6).clamp(0.12, 1.0);
        if let Some(previous) = last {
            ui.painter().line_segment([previous, point], stroke(1.6, accent().gamma_multiply(light)));
        }
        last = Some(point);
    }
    if animations() {
        anim_tick(ui.ctx());
    }
}
