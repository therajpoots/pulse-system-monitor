//! Everything around the main window: the pace of the readings while nobody looks, closing it,
//! hiding it next to the clock and bringing it back, and the windows that come along with it.

use egui::{Color32, FontFamily, Vec2};

use super::*;
use crate::alerts::Level;
use crate::awake::Phase;
use crate::engine::UiCmd;
use crate::icons::Icon;
use crate::sources::win;

const SETTINGS_WINDOW: &str = "pulse-settings";
const NETWORK_WINDOW: &str = "pulse-network";
const CLOSE_WINDOW: &str = "pulse-close";
const FINISH_WINDOW: &str = "pulse-finish";
const PLAN_WINDOW: &str = "pulse-plan";

/// Readings while nothing of Pulse is on screen come no faster than this.
const UNSEEN_INTERVAL_MS: u64 = 2000;

/// Answer to "Close Pulse?".
#[derive(Clone, Copy, PartialEq)]
enum Answer {
    Widget,
    Tray,
    Quit,
    Cancel,
}

impl App {
    /// Somebody is using one of the windows that are drawn in this frame.
    pub(super) fn in_use(&self, ctx: &egui::Context) -> bool {
        let busy = |i: &egui::InputState| i.pointer.has_pointer() || i.pointer.any_down() || !i.raw.events.is_empty();
        let side = |open: bool, id: &str| open && ctx.input_for(ViewportId::from_hash_of(id), busy);
        ctx.input(busy)
            || side(self.show_settings_window, SETTINGS_WINDOW)
            || side(self.show_network_window, NETWORK_WINDOW)
            || side(self.close_dialog, CLOSE_WINDOW)
            || side(self.finish_shown, FINISH_WINDOW)
            || side(self.plan_shown, PLAN_WINDOW)
    }

    /// How much is read and how often the window is drawn. While something of Pulse is on
    /// screen that is the user's rate; out of sight the heavy tables rest and nothing is drawn.
    pub(super) fn set_pace(&mut self, ctx: &egui::Context, minimized: bool) {
        let set = &self.tab_state.settings;
        let background = minimized && !self.show_settings_window && !self.show_network_window;
        // the overlay draws itself, on its own thread
        let unseen = background && !set.widget_visible;
        let lean = (self.widget_only && self.mode == Mode::Board) || (background && !set.overlay_visible);
        // small windows next to other programs are there to be followed: they never wait for seconds
        let floating = set.overlay_visible || set.widget_visible || (matches!(self.mode, Mode::Board | Mode::Bar) && !minimized);
        let wanted = match (floating, unseen) {
            (true, _) => set.interval_ms.min(1000),
            (_, true) => set.interval_ms.max(UNSEEN_INTERVAL_MS),
            _ => set.interval_ms,
        };
        if self.sampler.interval() != wanted {
            self.sampler.set_interval(wanted);
        }
        let raw_shown = (self.mode == Mode::Full && self.tab == Tab::Raw) || self.dash_tab == Some(Tab::Raw);
        self.sampler.lean.store(lean, Ordering::Relaxed);
        self.sampler.quiet.store(unseen, Ordering::Relaxed);
        self.sampler.want_raw.store(raw_shown && !minimized, Ordering::Relaxed);
        if let Some(services) = engine::get() {
            services.widget_shown.store(set.widget_visible || (self.widget_only && !minimized), Ordering::Relaxed);
        }

        if !unseen {
            self.unseen_since = None;
            self.trimmed = false;
            crate::theme::repaint_in(ctx, Duration::from_millis(self.sampler.interval().max(250)));
            return;
        }
        let since = *self.unseen_since.get_or_insert_with(Instant::now);
        if !self.trimmed && since.elapsed() >= Duration::from_secs(20) {
            self.trimmed = true;
            win::trim_memory();
        }
        ctx.request_repaint_after(Duration::from_secs(if self.trimmed { 60 } else { 21 }));
    }

    /// Puts the window away after a start with only the tray icon, and shows a window that came
    /// back once it has drawn something new.
    pub(super) fn settle_window(&mut self, ctx: &egui::Context) {
        self.frames = self.frames.saturating_add(1);
        let Some(hwnd) = self.hwnd else { return };
        if self.hidden {
            if self.frames == 3 {
                win::park_window(hwnd, true);
            } else if self.frames < 3 {
                ctx.request_repaint();
            }
        } else if self.reveal > 0 {
            self.reveal -= 1;
            if self.reveal == 0 {
                win::cloak(hwnd, false);
                ctx.send_viewport_cmd(ViewportCommand::Focus);
            }
            ctx.request_repaint();
        }
    }

    /// Keeps the settings file current, so a power cut costs at most half a minute of changes.
    pub(super) fn autosave(&mut self) {
        if self.last_settings_save.elapsed() > Duration::from_secs(30) {
            self.remember_window();
            self.save_settings();
            self.tab_state.disk.rest(crate::when::now());
            self.last_settings_save = Instant::now();
        }
    }

    // ---- commands of the tray icon and the services -------------------------------------

    pub(super) fn run_commands(&mut self, ctx: &egui::Context, chips: usize) {
        let Some(services) = engine::get() else { return };
        for command in services.take_commands() {
            match command {
                UiCmd::Show => self.bring_back(ctx, chips),
                UiCmd::OpenTab(key) => {
                    self.bring_back(ctx, chips);
                    if let Some(tab) = Tab::from_key(key) {
                        self.open_tab(ctx, tab, chips);
                    }
                }
                UiCmd::ToggleWidget if self.widget_only => {
                    // here the main window is the widget
                    if self.hidden || ctx.input(|i| i.viewport().minimized.unwrap_or(false)) {
                        self.unhide(ctx);
                    } else {
                        self.hide_in_tray(ctx);
                    }
                }
                UiCmd::ToggleWidget => self.toggle_widget(),
                UiCmd::ToggleOverlay => self.toggle_overlay(),
                UiCmd::OpenUpdate => {
                    self.bring_back(ctx, chips);
                    self.update.open(ctx);
                }
                UiCmd::Profile(key) => {
                    profiles::choose(&mut self.tab_state.settings, &key);
                    let info = self.sampler.shared.lock().map(|shared| Arc::clone(&shared.info));
                    if let Ok(info) = info {
                        hold::ask(ctx, &self.tab_state.settings, &info);
                    }
                }
                UiCmd::AutoProfile(wanted) => {
                    let set = &mut self.tab_state.settings;
                    let by_hand = set.profile.clone();
                    profiles::switch(set, wanted.unwrap_or(&by_hand));
                }
                UiCmd::KeepAwake(when) => self.tab_state.settings.keep_awake = when.to_owned(),
                UiCmd::AfterFinish(action) => self.tab_state.settings.after_finish = action.to_owned(),
                UiCmd::Disarm => self.tab_state.settings.after_finish = "none".to_owned(),
                UiCmd::PlanIn(minutes) => {
                    let set = &mut self.tab_state.settings;
                    (set.off_action, set.off_when, set.off_minutes) = ("shutdown".to_owned(), "in".to_owned(), minutes);
                    offtimer::make(set);
                }
                UiCmd::PlanOver => self.tab_state.settings.off_on = false,
                UiCmd::Charge(turn) => {
                    if let Some(info) = services.info() {
                        let about = Arc::clone(&info);
                        hold::switch(ctx, &mut self.tab_state.settings, &info, turn, move |set, state| hold::tell(set, &about, state.as_ref()));
                    }
                }
                UiCmd::BatteryIcon(on) => self.tab_state.settings.charge_icon = on,
                UiCmd::BatteryIconPlaced(file) => self.tab_state.settings.charge_icon_placed = file,
                UiCmd::Quit => {
                    self.quit(ctx);
                    return;
                }
            }
            self.save_settings();
            ctx.request_repaint();
        }
    }

    /// The charge limit and the fans: remembers what this PC can do, and asks once after the start
    /// for what should be held and is not. Windows' question never comes out of nowhere: while no
    /// window of Pulse is in sight a notification says what it is about.
    pub(super) fn look_after_the_keeper(&mut self, ctx: &egui::Context, snap: &Snapshot, info: &StaticInfo, unseen: bool) {
        if snap.seq == self.keeper_seq || !engine::get().is_some_and(|s| s.persist) {
            return;
        }
        self.keeper_seq = snap.seq;
        let set = &mut self.tab_state.settings;
        if let Some(words) = hold::learn(set, info, snap.keeper.as_ref()) {
            tray::notify(APP_NAME, words, Level::Info);
            self.save_settings();
            return;
        }
        if self.asked_to_hold || snap.seq < 2 {
            return;
        }
        if !hold::missing(set, info, snap.keeper.as_ref()) || !hold::worth_a_question(set, info) {
            // whatever is wanted later is asked for by the button that wants it
            self.asked_to_hold = snap.seq > 8;
        } else if !unseen {
            self.asked_to_hold = true;
            hold::ask(ctx, set, info);
        } else if !std::mem::replace(&mut self.keeper_announced, true) {
            tray::notify("The charge limit waits for you", here!("Open Pulse and say yes to Windows' question. Until then the laptop charges as usual."), Level::Info);
        }
    }

    /// Looks for a new version, offers it once, and starts it when it is in place.
    pub(super) fn look_after_updates(&mut self, ctx: &egui::Context, unseen: bool) {
        if self.closing || !(update::rehearsal() || engine::get().is_some_and(|s| s.persist)) {
            return;
        }
        update::tick(ctx, self.settings().update_check, self.started.elapsed());
        if update::stage() == update::Stage::InPlace {
            let mut args = self.args.clone();
            let place = match self.mode {
                _ if self.hidden => Some("--tray"),
                Mode::Dashboard => Some("--dashboard"),
                Mode::Board if self.widget_only => Some("--tray"),
                _ => ctx.input(|i| i.viewport().maximized.unwrap_or(false)).then_some("--maximized"),
            };
            args.extend(place.map(str::to_owned));
            if self.widget_only {
                args.push("--board".to_owned());
            }
            match update::start_new(&args) {
                Ok(()) => self.quit(ctx),
                Err(why) => update::give_up(ctx, why),
            }
            return;
        }
        let busy = self.tab_state.bench_hub.lock().map(|b| b.running).unwrap_or(false);
        if !busy {
            if let Some((title, words)) = self.update.offer(ctx, &self.tab_state.settings, unseen) {
                tray::notify(&title, &words, Level::Info);
            }
        }
    }

    /// Shows the window again, whatever it was: minimised, or hidden next to the clock.
    fn unhide(&mut self, ctx: &egui::Context) {
        if self.hidden {
            self.hidden = false;
            // a window that was never placed first has to move to its spot
            self.reveal = if self.placed { 2 } else { 4 };
            if let Some(hwnd) = self.hwnd {
                win::park_window(hwnd, false);
                if self.mode == Mode::Dashboard && self.placed {
                    win::mark_fullscreen(hwnd, true);
                }
            }
        }
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
        ctx.request_repaint();
    }

    /// The full window, in front.
    pub(super) fn bring_back(&mut self, ctx: &egui::Context, chips: usize) {
        self.unhide(ctx);
        if self.widget_only {
            self.set_mode(ctx, Mode::Full, chips);
        }
    }

    pub(super) fn open_tab(&mut self, ctx: &egui::Context, tab: Tab, chips: usize) {
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        if matches!(self.mode, Mode::Bar | Mode::Board) && !maximized {
            self.set_mode(ctx, Mode::Full, chips);
        }
        self.tab = tab;
        if self.mode == Mode::Dashboard || maximized {
            self.dash_tab = Some(tab);
        }
        self.network_page.close();
        self.pcs_page.close();
    }

    // ---- closing ------------------------------------------------------------------------

    /// Close button: quit, keep only the widget, hide next to the clock, or ask.
    pub(super) fn request_close(&mut self, ctx: &egui::Context) {
        match self.settings().close_action.as_str() {
            "close" => self.quit(ctx),
            "tray" => self.hide_in_tray(ctx),
            "widget" if !self.widget_only => self.keep_widget_only(ctx),
            _ => {
                if ctx.input(|i| i.viewport().minimized.unwrap_or(false)) {
                    ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                }
                self.close_remember = false;
                self.close_dialog = true;
                ctx.request_repaint();
            }
        }
    }

    pub(super) fn quit(&mut self, ctx: &egui::Context) {
        self.closing = true;
        self.save_settings();
        ctx.send_viewport_cmd(ViewportCommand::Close);
        // the window acts on it in the next frame, which would be long in coming when hidden
        ctx.request_repaint();
    }

    /// The main window becomes the widget (board layout), the separate widget window is hidden
    /// and the sampler drops to the lean schedule; the strip's buttons bring the full app back.
    fn keep_widget_only(&mut self, ctx: &egui::Context) {
        let chips = self.last_chip_count;
        self.widget_only = true;
        self.tab_state.settings.widget_visible = false;
        self.set_mode(ctx, Mode::Board, chips);
        self.sampler.lean.store(true, Ordering::Relaxed);
        self.save_settings();
    }

    /// Leaves only the tray icon; alerts, the training tracker and the history go on.
    pub(super) fn hide_in_tray(&mut self, ctx: &egui::Context) {
        self.remember_window();
        self.show_settings_window = false;
        self.show_network_window = false;
        self.network_page.close();
        self.close_dialog = false;
        self.tab_state.board_edit = false;
        self.tab_state.board_drag = None;
        if !tray::AVAILABLE {
            ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
            self.save_settings();
            return;
        }
        // without the icon there would be no way back
        self.tab_state.settings.tray_icon = true;
        if !self.tab_state.settings.tray_hint {
            self.tab_state.settings.tray_hint = true;
            tray::notify(
                "Pulse is still running",
                "It sits next to the clock now. Click its icon to open it again; if you do not see the icon, click the small ^ arrow there first.",
                alerts::Level::Info,
            );
        }
        if self.mode == Mode::Dashboard {
            self.leave_fullscreen(ctx);
        }
        if let Some(hwnd) = self.hwnd {
            win::park_window(hwnd, true);
        }
        self.hidden = true;
        self.save_settings();
        ctx.request_repaint();
    }

    pub(super) fn close_question(&mut self, ctx: &egui::Context) {
        if !self.close_dialog {
            return;
        }
        let running = engine::get().and_then(|s| {
            let training = s.training.lock().ok()?;
            let run = training.main_run().filter(|r| !r.idle())?;
            Some(format!("{} is running, for {}", run.record.title, fmt_duration(run.record.seconds(when::now()))))
        });
        let planned = engine::get().and_then(|s| off_card::short(s, &engine::settings(), s.utc_offset));
        let widget_only = self.widget_only;
        let mut always = self.close_remember;
        let mut answer = None;
        let content = |ui: &mut Ui| {
            ui.label(RichText::new("Close Pulse?").size(18.0).strong().color(TEXT()));
            ui.add_space(8.0);
            if let Some(running) = &running {
                notice(ui, Icon::Brain, AMBER, &format!("{running}. If you quit, Pulse stops recording it and no longer keeps the PC awake. The job itself goes on."));
                ui.add_space(8.0);
            }
            if let Some([planned, _]) = &planned {
                notice(ui, Icon::Clock, AMBER, &format!("Planned: {planned}. It only happens while Pulse runs, so hide it instead of quitting."));
                ui.add_space(8.0);
            }
            ui.spacing_mut().item_spacing.y = 6.0;
            if !widget_only && choice_row(ui, Icon::Grid, "Keep the widget", "This window turns into the small widget. Everything else rests.", accent()).clicked() {
                answer = Some(Answer::Widget);
            }
            let (title, text) = if tray::AVAILABLE {
                ("Hide next to the clock", "No window at all. Alerts, load monitoring and the history go on; the icon opens Pulse again.")
            } else {
                ("Minimise it", "The window goes into the task bar. Alerts, load monitoring and the history go on.")
            };
            if choice_row(ui, Icon::Tray, title, text, BLUE).clicked() {
                answer = Some(Answer::Tray);
            }
            if choice_row(ui, Icon::Power, "Quit Pulse", "Stops everything. Nothing is watched or recorded until you start it again.", RED).clicked() {
                answer = Some(Answer::Quit);
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if !widget_only {
                    ui.checkbox(&mut always, RichText::new("Always do this").size(11.0).color(MUTED())).on_hover_text("You can change it later in Settings > General");
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ghost_button(ui, None, "Cancel", MUTED()).clicked() {
                        answer = Some(Answer::Cancel);
                    }
                });
            });
        };
        let room = ctx.screen_rect().size();
        let dismissed = if room.x >= 440.0 && room.y >= 360.0 {
            let modal = egui::Modal::new(Id::new(CLOSE_WINDOW)).frame(popup_frame()).show(ctx, |ui| {
                ui.set_width(400.0);
                let mut content = content;
                content(ui);
            });
            modal.should_close()
        } else {
            // the bar and small widgets have no room for it
            self.popup(ctx, CLOSE_WINDOW, "Close Pulse?", 430.0, true, content)
        };
        self.close_remember = always;
        let Some(answer) = answer.or(dismissed.then_some(Answer::Cancel)) else { return };
        self.close_dialog = false;
        let remember = |key: &str, set: &mut UserSettings| {
            if always {
                set.close_action = key.to_owned();
            }
        };
        match answer {
            Answer::Widget => {
                remember("widget", &mut self.tab_state.settings);
                self.keep_widget_only(ctx);
            }
            Answer::Tray => {
                remember("tray", &mut self.tab_state.settings);
                self.hide_in_tray(ctx);
            }
            Answer::Quit => {
                remember("close", &mut self.tab_state.settings);
                self.quit(ctx);
            }
            Answer::Cancel => {}
        }
        ctx.request_repaint();
    }

    // ---- the countdown before the PC goes down ------------------------------------------

    pub(super) fn finish_question(&mut self, ctx: &egui::Context) {
        self.finish_shown = false;
        let Some(services) = engine::get() else { return };
        let set = engine::settings();
        let now = when::now();
        let (phase, going_down, ended) = match services.awake.lock() {
            Ok(st) => (st.phase, st.going_down(), st.ended.as_ref().map(|r| (r.title.clone(), r.outcome, r.seconds(now)))),
            Err(_) => return,
        };
        let action = awake::action_name(&set.after_finish);
        // what the ring shows: share left, seconds left, colour
        let (left, share, color, headline) = match phase {
            Phase::Countdown { until } => {
                let left = (until - now).max(0.0);
                (left, left / awake::COUNTDOWN_S, accent(), format!("{action} in {}", clock_left(left)))
            }
            // somebody is back: says so for a moment, then leaves them alone
            Phase::Postponed { until } if awake::POSTPONE_S - (until - now) < 25.0 => {
                let left = (until - now).max(0.0);
                (left, left / awake::POSTPONE_S, AMBER, "Paused: you are back".to_owned())
            }
            Phase::Acting if going_down => (0.0, 0.0, RED, "Going down now".to_owned()),
            _ => return,
        };
        self.finish_shown = true;
        let paused = matches!(phase, Phase::Postponed { .. });
        let story = match &ended {
            Some((title, outcome, seconds)) => format!("{title} {} after {}.", outcome.label(), fmt_duration(*seconds)),
            None => "The GPU job is over.".to_owned(),
        };
        let hint = if paused {
            format!("Asks again in {} if nobody touches the PC.", clock_left(left))
        } else {
            "Moving the mouse or pressing a key pauses this.".to_owned()
        };
        let mut cancel = false;
        let mut act = false;
        let closed = self.popup(ctx, FINISH_WINDOW, "Pulse: the GPU job is over", 420.0, false, |ui| {
            ui.horizontal(|ui| {
                progress_ring(ui, 92.0, share as f32, color, &clock_left(left), "");
                ui.add_space(12.0);
                ui.vertical(|ui| {
                    ui.set_width(ui.available_width());
                    ui.add_space(6.0);
                    ui.label(RichText::new(&headline).size(18.0).strong().color(TEXT()));
                    ui.add_space(2.0);
                    ui.add(egui::Label::new(RichText::new(&story).size(11.5).color(MUTED())).wrap());
                    ui.add_space(2.0);
                    ui.add(egui::Label::new(RichText::new(&hint).size(10.5).color(if paused { AMBER } else { DIM() })).wrap());
                });
            });
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if action_button(ui, Some(Icon::Close), "Cancel, stay on", accent(), true).clicked() {
                    cancel = true;
                }
                if ghost_button(ui, Some(Icon::Power), &format!("{action} now"), AMBER).clicked() {
                    act = true;
                }
            });
        });
        if cancel || closed {
            awake::cancel(&services.awake, set.after_finish_every);
            if !set.after_finish_every {
                self.tab_state.settings.after_finish = "none".to_owned();
                self.save_settings();
            }
        } else if act {
            awake::act_now(&services.awake, &set, now);
        }
        ctx.request_repaint_after(Duration::from_millis(if cancel || act { 50 } else { 1000 }));
    }

    /// The last minute before a planned shutdown.
    pub(super) fn plan_question(&mut self, ctx: &egui::Context) {
        self.plan_shown = false;
        let Some(services) = engine::get() else { return };
        let set = engine::settings();
        let now = when::now();
        let (phase, chosen) = match services.off.lock() {
            Ok(st) => (st.phase, offtimer::name(st.chosen(&set)).to_owned()),
            Err(_) => return,
        };
        let (left, share, color, headline) = match phase {
            offtimer::Phase::Countdown { until } => {
                let left = (until - now).max(0.0);
                (left, left / offtimer::WARNING_S, accent(), format!("{chosen} in {}", clock_left(left)))
            }
            offtimer::Phase::Acting { at, .. } if now - at < 10.0 => (0.0, 0.0, RED, "Going down now".to_owned()),
            _ => return,
        };
        self.plan_shown = true;
        let story = match set.off_when.as_str() {
            "in" | "at" => "You planned it in Pulse.".to_owned(),
            "program" => format!("{} has ended.", set.off_program),
            "download" => "The download is done: the network is quiet.".to_owned(),
            _ => "Nobody has touched this PC for a while. Move the mouse to stay on.".to_owned(),
        };
        let (mut cancel, mut later, mut act) = (false, false, false);
        let closed = self.popup(ctx, PLAN_WINDOW, "Pulse: planned shutdown", 440.0, false, |ui| {
            ui.horizontal(|ui| {
                progress_ring(ui, 92.0, share as f32, color, &clock_left(left), "");
                ui.add_space(12.0);
                ui.vertical(|ui| {
                    ui.set_width(ui.available_width());
                    ui.add_space(12.0);
                    ui.label(RichText::new(&headline).size(18.0).strong().color(TEXT()));
                    ui.add_space(2.0);
                    ui.add(egui::Label::new(RichText::new(&story).size(11.5).color(MUTED())).wrap());
                });
            });
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                cancel = action_button(ui, Some(Icon::Close), "Cancel, stay on", accent(), true).clicked();
                later = ghost_button(ui, Some(Icon::Clock), "10 min later", BLUE).clicked();
                act = ghost_button(ui, Some(Icon::Power), &format!("{chosen} now"), AMBER).clicked();
            });
        });
        if cancel || closed {
            offtimer::cancel(services, &set);
        } else if later {
            offtimer::later(services, &set, offtimer::LATER_S);
        } else if act {
            offtimer::at_once(services, &set);
        }
        ctx.request_repaint_after(Duration::from_millis(if cancel || later || act { 50 } else { 500 }));
    }

    // ---- windows of their own -----------------------------------------------------------

    /// A small window for one question, in the middle of the screen the main window is on. Its
    /// height follows the content. Returns true when it was closed (Esc or the system).
    fn popup(&self, ctx: &egui::Context, id: &str, title: &str, width: f32, focus: bool, mut content: impl FnMut(&mut Ui)) -> bool {
        const MARGIN: f32 = 18.0;
        let height_key = Id::new((id, "height"));
        let height: Option<f32> = ctx.data(|d| d.get_temp(height_key));
        let size = vec2(width, height.unwrap_or(260.0));
        let scale = ctx.pixels_per_point().max(0.1);
        let monitor = self.hwnd.filter(|_| !self.hidden).and_then(win::window_monitor_rect).unwrap_or_else(|| {
            let (w, h, _) = win::display_mode();
            (0, 0, w as i32, h as i32)
        });
        let middle = pos2((monitor.0 + monitor.2) as f32 / 2.0 / scale, (monitor.1 + monitor.3) as f32 / 2.0 / scale);
        let builder = ViewportBuilder::default()
            .with_title(title)
            .with_inner_size(size)
            .with_position(middle - size / 2.0)
            .with_decorations(false)
            .with_resizable(false)
            .with_active(focus)
            .with_visible(height.is_some())
            .with_window_level(WindowLevel::AlwaysOnTop)
            .with_icon(Arc::clone(&self.icon));
        let closed = ctx.show_viewport_immediate(ViewportId::from_hash_of(id), builder, |ctx, class| {
            if class == ViewportClass::Embedded {
                let modal = egui::Modal::new(Id::new(id)).frame(popup_frame()).show(ctx, |ui| {
                    ui.set_width(width - 2.0 * MARGIN);
                    content(ui);
                });
                return modal.should_close();
            }
            let frame = egui::Frame::new().fill(CARD()).inner_margin(egui::Margin::same(MARGIN as i8));
            let used = egui::CentralPanel::default().frame(frame).show(ctx, |ui| ui.scope(|ui| content(ui)).response.rect.height()).inner;
            let wanted = (used + 2.0 * MARGIN).ceil();
            if height.map(|h| (h - wanted).abs() > 1.0).unwrap_or(true) {
                ctx.data_mut(|d| d.insert_temp(height_key, wanted));
                ctx.request_repaint_of(ViewportId::ROOT);
            }
            ctx.input(|i| i.key_pressed(egui::Key::Escape) || i.viewport().close_requested())
        });
        // round corners and the border colour, once per window
        if let Some(hwnd) = win::find_window(title) {
            let styled_key = Id::new((id, "styled"));
            if ctx.data(|d| d.get_temp::<isize>(styled_key)) != Some(hwnd) {
                win::style_window(hwnd, (BORDER().r(), BORDER().g(), BORDER().b()));
                ctx.data_mut(|d| d.insert_temp(styled_key, hwnd));
            }
        }
        closed
    }

    /// The network details with the world map: above the page, or in a window of their own when the bar or
    /// the widget asks for them, which are too small for a page.
    fn open_network(&mut self, ctx: &egui::Context, from: ViewportId) {
        let room = ctx.screen_rect().size();
        let minimized = ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        let has_room = matches!(self.mode, Mode::Full | Mode::Dashboard) && room.x >= 520.0 && room.y >= 360.0;
        let here = from == ViewportId::ROOT && has_room && !minimized && !self.hidden;
        self.show_network_window = !here;
        if here {
            self.pcs_page.close();
            self.network_page.open(ctx);
        } else {
            self.network_page.close();
        }
    }

    /// The pages above the page: the network details, and the PCs of the user.
    pub(super) fn pages_above(&mut self, ctx: &egui::Context, tab_ctx: &tabs::TabCtx) {
        let has_room = matches!(self.mode, Mode::Full | Mode::Dashboard);
        if tabs_pcs::take_asked(ctx) && has_room {
            self.network_page.close();
            self.pcs_page.open(ctx);
        }
        if !has_room {
            self.network_page.close();
            self.pcs_page.close();
        }
        let state = &mut self.tab_state;
        self.network_page.show(ctx, "network_page", |ui| netwindow::show(ui, tab_ctx, state));
        self.pcs_page.show(ctx, "pcs_page", |ui| tabs_pcs::page(ui, tab_ctx, state));
    }

    /// The settings and the network window; both also work while the main window is minimised.
    pub(super) fn side_windows(&mut self, ctx: &egui::Context, tab_ctx: &tabs::TabCtx) {
        if let Some(from) = tabs::take_open_network(ctx) {
            self.open_network(ctx, from);
        }
        if self.screenshot.is_some() {
            return;
        }
        let level = if self.settings().always_on_top || self.mode == Mode::Dashboard { WindowLevel::AlwaysOnTop } else { WindowLevel::Normal };
        let mut windows = [
            (self.show_settings_window, SETTINGS_WINDOW, "Pulse — settings", vec2(980.0, 780.0), vec2(420.0, 320.0)),
            (self.show_network_window, NETWORK_WINDOW, "Pulse — network", vec2(1040.0, 860.0), vec2(520.0, 320.0)),
        ];
        for (open, id, title, size, least) in &mut windows {
            if !*open {
                continue;
            }
            let settings = *id == SETTINGS_WINDOW;
            let builder = ViewportBuilder::default()
                .with_title(*title)
                .with_inner_size(*size)
                .with_min_inner_size(*least)
                .with_window_level(level)
                .with_icon(Arc::clone(&self.icon));
            let state = &mut self.tab_state;
            ctx.show_viewport_immediate(ViewportId::from_hash_of(*id), builder, |ctx, class| {
                let mut body = |ui: &mut Ui| side_body(ui, tab_ctx, state, settings);
                if class == ViewportClass::Embedded {
                    egui::Window::new(*title).open(open).default_size(*size * 0.85).show(ctx, body);
                } else {
                    let frame = egui::Frame::new().fill(BG()).inner_margin(egui::Margin::symmetric(12, 10));
                    zoom::escape(ctx);
                    egui::CentralPanel::default().frame(frame).show(ctx, |ui| body(ui));
                    let mut limits = std::mem::take(&mut state.limits);
                    limits.show(ctx, tab_ctx, state);
                    state.limits = limits;
                    zoom::finish(ctx);
                    if ctx.input(|i| i.viewport().close_requested()) {
                        *open = false;
                        state.limits.leave(ctx.viewport_id());
                    }
                }
            });
        }
        self.show_settings_window = windows[0].0;
        self.show_network_window = windows[1].0;
    }
}

/// Content of the settings or the network window.
pub(super) fn side_body(ui: &mut Ui, tab_ctx: &tabs::TabCtx, state: &mut tabs::TabState, settings: bool) {
    if !settings {
        netwindow::show(ui, tab_ctx, state);
        return;
    }
    egui::ScrollArea::vertical().id_salt("settings_body").auto_shrink([false, false]).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new("PULSE SETTINGS").size(13.0).strong());
            ui.label(RichText::new("changes apply immediately and are saved").size(10.0).color(DIM()));
        });
        ui.add_space(4.0);
        crate::tabs_settings::settings_panel(ui, tab_ctx, state);
    });
}

/// Something about a line of a list, above the page: opened by a click, closed by the red dot, by
/// Esc or by a click beside it.
#[derive(Default)]
pub(crate) struct Popup {
    since: Option<f64>,
}

impl Popup {
    /// The second click of a double click lands beside a popup that the first one opened.
    const SETTLE_S: f64 = 0.45;

    pub fn open(&mut self, ctx: &egui::Context) {
        self.since.get_or_insert(ctx.input(|i| i.time));
    }

    pub fn close(&mut self) {
        self.since = None;
    }

    pub fn is_open(&self) -> bool {
        self.since.is_some()
    }

    /// Draws it while it is open, `most` large. `stays`: a question lies on top and closes first.
    pub fn show(&mut self, ctx: &egui::Context, id: &str, most: Vec2, stays: bool, add: impl FnOnce(&mut Ui)) {
        let Some(since) = self.since else { return };
        let screen = ctx.screen_rect().size();
        let mut dot = false;
        let modal = egui::Modal::new(Id::new(id)).frame(popup_frame()).show(ctx, |ui| {
            ui.set_width((screen.x - 80.0).max(240.0).min(most.x));
            ui.set_height((screen.y - 90.0).max(200.0).min(most.y));
            let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 12.0), Sense::hover());
            let y = bar.top() + 1.0;
            ui.painter().text(pos2(bar.right(), y), Align2::RIGHT_CENTER, "Esc closes", FontId::proportional(10.0), DIM());
            dot = zoom::close_dot(ui, pos2(bar.left() + 6.0, y), ui.id().with("close"));
            add(ui);
        });
        let settled = ctx.input(|i| i.time) - since > Self::SETTLE_S;
        if !stays && (dot || (modal.should_close() && settled)) {
            self.close();
        }
    }
}

pub(crate) fn popup_frame() -> egui::Frame {
    let p = palette();
    egui::Frame::new()
        .fill(p.card)
        .stroke(stroke(1.0, p.card_border))
        .corner_radius(12.0)
        .shadow(egui::epaint::Shadow { offset: [0, 6], blur: 28, spread: 0, color: Color32::from_black_alpha(110) })
        .inner_margin(egui::Margin::same(18))
}

/// Tinted line with an icon: something to know before answering.
pub(crate) fn notice(ui: &mut Ui, icon: Icon, color: Color32, text: &str) {
    let width = ui.available_width();
    let galley = ui.painter().layout(text.to_owned(), FontId::new(11.0, FontFamily::Proportional), TEXT(), (width - 46.0).max(40.0));
    let height = galley.size().y.max(18.0) + 16.0;
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 8.0, color.gamma_multiply(0.12));
    painter.rect_stroke(rect, 8.0, stroke(1.0, color.gamma_multiply(0.45)), egui::StrokeKind::Inside);
    icons::draw(painter, Rect::from_center_size(pos2(rect.left() + 19.0, rect.center().y), vec2(16.0, 16.0)), icon, color);
    painter.galley(pos2(rect.left() + 36.0, rect.center().y - galley.size().y / 2.0), galley, TEXT());
}

/// "1:42"
pub(crate) fn clock_left(seconds: f64) -> String {
    let s = seconds.max(0.0).ceil() as u64;
    format!("{}:{:02}", s / 60, s % 60)
}
