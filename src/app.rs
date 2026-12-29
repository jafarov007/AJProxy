use eframe::App;
use egui::{self, CentralPanel, Frame, Key, Modifiers, Rect};
use std::path::PathBuf;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::capture::Snapshot;
use crate::graphql;
use crate::insight::Stats;
use crate::models::*;
use crate::net::message::message_text;
use crate::net::{message::split_text, Draft};
use crate::proxy::filters::noise_kind;
use crate::proxy::filters::{self, NoiseFilterFlags};
use crate::proxy::landing;
use crate::proxy::{history, holding};
use crate::session::Step;
use crate::storage::{self, JsonFile};
use crate::theme::*;
use crate::ui::toast::{show_toasts, toast_error};
use crate::ui::{
    access, apis, comparer, crawl, dashboard, decoder, extensions, grpc, intercept, intruder, kit,
    probe, repeater, scanner, sessions, settings, shell, target_map, traffic, websocket,
};

pub struct AJProxyApp {
    pub active_tab: Tab,
    pub history: Snapshot<HttpEntry>,
    /// The history without noise, for the noise settings next to it.
    pub visible: Vec<Arc<HttpEntry>>,
    pub visible_noise: Option<NoiseFilterFlags>,
    /// How many requests each noise filter hides.
    pub hidden: [usize; 3],
    /// Changes with every change of `visible`.
    pub visible_version: u64,
    /// Numbers for the dashboard, with what they were made from.
    pub stats: (Stats, (u64, u64)),
    pub selected_entry: Option<u32>,
    pub filter_state: FilterState,
    pub marks: Marks,
    pub detail_view: traffic::DetailView,
    pub intercept_state: InterceptState,
    pub repeater_tabs: Vec<RepeaterTab>,
    pub active_repeater_tab: usize,
    pub intruder: IntruderState,
    pub sessions: SessionsState,
    pub access: AccessState,
    pub decoder_state: DecoderState,
    pub comparer_state: ComparerState,
    pub target_map: target_map::TargetMap,
    pub crawl: crawl::CrawlState,
    pub scanner: scanner::ScannerState,
    pub apis: apis::ApisState,
    pub extensions: extensions::ExtensionsState,
    pub settings: AppSettings,
    pub ws_sub_tab: WsSubTab,
    pub ws_history_state: WsHistoryState,
    pub ws_intercept_state: WsInterceptState,
    pub ws_repeater_tabs: Vec<WsRepeaterTab>,
    pub active_ws_repeater_tab: usize,
    pub ws_connections: Vec<WsConnection>,
    pub ws_frames: Snapshot<WsFrameEntry>,
    settings_file: JsonFile,
    workspace_file: JsonFile,
    apis_file: JsonFile,
    saved_at: Instant,
    /// The setting that was last put into effect.
    kept_traffic: Option<bool>,
    is_saving_traffic: bool,
    /// Begins or ends to save the traffic, which can take long on a busy disk.
    /// Returns which files could not be read completely.
    switching: Option<JoinHandle<std::io::Result<Vec<PathBuf>>>>,
    pub system_is_dark: bool,
}

fn open_workspace(ctx: &egui::Context, project: &str) -> (JsonFile, Workspace) {
    let path = storage::project_dir(project).join("workspace.json");
    let (file, workspace, problem) = JsonFile::open(path);
    if let Some(problem) = problem {
        toast_error(ctx, format!("The open tabs could not be read: {problem}"));
    }
    (file, workspace.unwrap_or_default())
}

fn tell_unreadable(ctx: &egui::Context, files: Vec<std::path::PathBuf>) {
    for file in files {
        let file = file.display();
        let text = format!("Some saved traffic is damaged. The original was kept as {file}");
        toast_error(ctx, text);
    }
}

impl AJProxyApp {
    pub fn new(ctx: &egui::Context) -> Self {
        // Fonts have to be there before the first frame.
        let waker = ctx.clone();
        // Bursts of traffic are shown together.
        crate::wake::set_waker(move || waker.request_repaint_after(Duration::from_millis(50)));
        let dir = storage::dir();
        let (settings_file, settings, problem) =
            JsonFile::open::<AppSettings>(dir.join("settings.json"));
        if let Some(problem) = problem {
            toast_error(ctx, format!("The settings could not be read: {problem}"));
        }
        let mut settings = settings.unwrap_or_default();
        if settings.passthrough_hosts == crate::models::PASSED_ON_AT_FIRST {
            settings.passthrough_hosts = crate::models::PASSED_ON.into();
        }
        if !storage::project_dir(&settings.project).is_dir() {
            settings.project.clear();
        }
        let (workspace_file, mut workspace) = open_workspace(ctx, &settings.project);
        let tests = std::mem::take(&mut workspace.tests);
        let mut app = Self::with(settings, workspace, settings_file, workspace_file);
        crate::targets::restore_tests(tests);
        filters::update_match_rules(app.settings.match_rules.clone());
        filters::update_header_injection_rules(app.settings.header_injection_rules.clone());
        holding::choose_frame_hosts(app.settings.ws_scope_hosts.clone());
        crate::theme::follow(ctx, app.settings.appearance, false);
        crate::lang::choose(app.settings.language);
        app.open_apis(ctx);
        app.follow_keep_traffic(ctx);
        app.finish_switching(ctx);
        history::update_captured_entries(&mut app.history);
        app.marks.keep_only(&app.history.entries);
        app.settings.choose_connections();
        crate::scanner::start();
        crate::proxy::listener::sync_listeners(&app.settings.listeners);
        app
    }

    pub fn with(
        settings: AppSettings,
        mut workspace: Workspace,
        settings_file: JsonFile,
        workspace_file: JsonFile,
    ) -> Self {
        if workspace.repeater_tabs.is_empty() {
            workspace.repeater_tabs.push(RepeaterTab::blank(1));
        }
        if workspace.sockets.is_empty() {
            workspace.sockets.push(WsRepeaterTab::default());
        }

        Self {
            active_tab: Tab::Dashboard,
            history: Snapshot::default(),
            visible: vec![],
            visible_noise: None,
            hidden: [0; 3],
            visible_version: 0,
            stats: Default::default(),
            selected_entry: None,
            filter_state: FilterState::default(),
            marks: workspace.marks,
            detail_view: traffic::DetailView::default(),
            intercept_state: InterceptState::default(),
            repeater_tabs: workspace.repeater_tabs,
            active_repeater_tab: 0,
            intruder: workspace.intruder,
            sessions: SessionsState::new(workspace.sessions),
            access: workspace.access,
            decoder_state: DecoderState::default(),
            comparer_state: ComparerState::default(),
            target_map: Default::default(),
            crawl: Default::default(),
            scanner: scanner::ScannerState::new(workspace.hidden_findings, workspace.scan_findings),
            apis: apis::ApisState::new(vec![]),
            apis_file: JsonFile::new(storage::project_dir(&settings.project).join("apis.json")),
            extensions: extensions::ExtensionsState::new(&settings.enabled_extensions),
            settings,
            ws_sub_tab: WsSubTab::default(),
            ws_history_state: WsHistoryState::default(),
            ws_intercept_state: WsInterceptState::default(),
            ws_repeater_tabs: workspace.sockets,
            active_ws_repeater_tab: 0,
            ws_connections: vec![],
            ws_frames: Snapshot::default(),
            settings_file,
            workspace_file,
            saved_at: Instant::now(),
            kept_traffic: None,
            is_saving_traffic: false,
            switching: None,
            system_is_dark: false,
        }
    }

    /// Waits until the traffic is saved, or until its files are gone.
    fn finish_switching(&mut self, ctx: &egui::Context) {
        let Some(switching) = self.switching.take() else {
            return;
        };
        let failed = |_| Err(std::io::Error::other("an error in AJProxy itself"));
        match switching.join().unwrap_or_else(failed) {
            Ok(unreadable) => {
                self.is_saving_traffic = self.kept_traffic == Some(true);
                tell_unreadable(ctx, unreadable);
            }
            Err(error) => toast_error(ctx, format!("Traffic is not saved: {error}")),
        }
    }

    fn follow_keep_traffic(&mut self, ctx: &egui::Context) {
        // One after the other, as both use the same files.
        if self
            .switching
            .as_ref()
            .is_some_and(|own| !own.is_finished())
        {
            return;
        }
        self.finish_switching(ctx);
        if self.kept_traffic == Some(self.settings.keep_traffic) {
            return;
        }
        self.kept_traffic = Some(self.settings.keep_traffic);
        let dir = storage::project_dir(&self.settings.project);
        let wake = ctx.clone();
        if self.settings.keep_traffic {
            self.switching = Some(std::thread::spawn(move || {
                crate::problems::keep_file(true);
                // Fails in a second window, which then only shows its own
                // traffic.
                let result = history::start_archives(&dir);
                wake.request_repaint();
                result
            }));
            return;
        }
        let was_saving = std::mem::take(&mut self.is_saving_traffic);
        let mut files = vec![];
        if was_saving {
            for (file, name) in [
                (&mut self.workspace_file, "workspace.json"),
                (&mut self.apis_file, "apis.json"),
            ] {
                files.push(std::mem::replace(file, JsonFile::new(dir.join(name))));
            }
            self.apis.has_changed = true;
        }
        self.switching = Some(std::thread::spawn(move || {
            crate::problems::keep_file(false);
            if was_saving {
                history::stop_archives(true);
            }
            files.iter_mut().for_each(JsonFile::delete);
            wake.request_repaint();
            Ok(vec![])
        }));
    }

    fn open_apis(&mut self, ctx: &egui::Context) {
        let path = storage::project_dir(&self.settings.project).join("apis.json");
        let (file, list, problem) = JsonFile::open(path);
        if let Some(problem) = problem {
            toast_error(ctx, format!("The API files could not be read: {problem}"));
        }
        self.apis_file = file;
        self.apis = apis::ApisState::new(list.unwrap_or_default());
    }

    /// Puts away the traffic and the tabs of the open project and shows those
    /// of another one, which is created if there is none with this name.
    pub fn open_project(&mut self, ctx: &egui::Context, name: &str) {
        if name == self.settings.project || !self.settings.keep_traffic {
            return;
        }
        self.finish_switching(ctx);
        websocket::repeater::close_all(&mut self.ws_repeater_tabs);
        if let Err(error) = self.save_all() {
            toast_error(ctx, format!("The open project could not be saved: {error}"));
            return;
        }
        if let Some(crawl) = &self.crawl.crawl {
            crawl.leave();
        }
        let dir = storage::project_dir(name);
        match history::switch_archives(&dir) {
            Ok(unreadable) => tell_unreadable(ctx, unreadable),
            Err(error) => {
                toast_error(ctx, format!("The project could not be opened: {error}"));
                return;
            }
        }
        crate::extensions::output().findings.clear();
        crate::session::clear();
        self.settings.project = name.to_string();

        let (workspace_file, mut workspace) = open_workspace(ctx, name);
        crate::targets::restore_tests(std::mem::take(&mut workspace.tests));
        // Everything is new, except for what does not belong to a project.
        let mut settings_file = JsonFile::new(storage::dir().join("settings.json"));
        std::mem::swap(&mut settings_file, &mut self.settings_file);
        let new = Self::with(
            self.settings.clone(),
            workspace,
            settings_file,
            workspace_file,
        );
        let old = std::mem::replace(self, new);
        self.active_tab = old.active_tab;
        self.detail_view = old.detail_view;
        self.intercept_state = old.intercept_state;
        self.ws_intercept_state = old.ws_intercept_state;
        self.decoder_state = old.decoder_state;
        self.extensions = old.extensions;
        self.kept_traffic = old.kept_traffic;
        self.system_is_dark = old.system_is_dark;
        self.is_saving_traffic = true;
        self.open_apis(ctx);
        // What was drawn for the old traffic is of no use.
        self.visible_version = old.visible_version + 1;
        history::update_captured_entries(&mut self.history);
        self.marks.keep_only(&self.history.entries);
    }

    /// Saves settings and open tabs if they changed.
    fn save(&mut self) -> std::io::Result<()> {
        self.saved_at = Instant::now();
        self.settings.ws_scope_hosts = holding::frame_hosts();
        self.settings_file.save(&self.settings)?;
        if self.is_saving_traffic {
            self.workspace_file.save(&serde_json::json!({
                "repeater_tabs": self.repeater_tabs,
                "sockets": self.ws_repeater_tabs,
                "intruder": self.intruder,
                "tests": crate::targets::tests(),
                "marks": self.marks,
                "sessions": self.sessions.list,
                "access": self.access,
                "hidden_findings": self.scanner.hidden,
                "scan_findings": self.scanner.probe.findings,
            }))?;
            // These can be long and rarely change.
            if self.apis.has_changed {
                self.apis_file.finish()?;
                self.apis_file.save(&self.apis.list)?;
                self.apis.has_changed = false;
            }
        }
        Ok(())
    }

    pub fn sync_live_traffic(&mut self) {
        filters::update_noise_filter_settings(self.settings.noise_flags());
        holding::choose_http(
            self.settings.intercept_requests,
            self.settings.intercept_responses,
        );
        filters::update_passthrough_hosts(&self.settings.passthrough_hosts);
        self.settings.choose_connections();
        crate::session::choose(&self.sessions.list);

        let noise = self.settings.noise_flags();
        let has_new = history::update_captured_entries(&mut self.history);
        if has_new || self.visible_noise.as_ref() != Some(&noise) {
            let mut hidden = [0; 3];
            let is_visible = |e: &&Arc<HttpEntry>| {
                let kind = noise_kind(&noise, &e.host, &e.path, &e.content_type);
                kind.map(|kind| hidden[kind] += 1).is_none()
            };
            self.visible = self
                .history
                .entries
                .iter()
                .filter(is_visible)
                .cloned()
                .collect();
            self.hidden = hidden;
            // Filter results of the previous settings are of no use.
            self.filter_state.shown = Default::default();
            self.visible_noise = Some(noise);
            self.visible_version += 1;
        }
        websocket::repeater::receive(&mut self.ws_repeater_tabs);
        self.ws_connections = history::get_ws_connections();
        history::update_ws_frames(&mut self.ws_frames);
        self.scanner.update(&self.settings);
    }

    /// Groups captured paths by origin, keeping what the user expanded or
    /// scoped out in the previous tree.
    fn open_in(&mut self, tool: Tool, mut request: OutgoingRequest) {
        request.draft.text = origin_form(&request.draft.text);
        match tool {
            Tool::Repeater => {
                let (head, body) = split_text(&request.draft.text);
                let head = crate::proxy::filters::apply_header_injection_rules(
                    &request.target.host,
                    head.to_string(),
                );
                let text = format!("{}\r\n\r\n{body}", head.trim_end_matches(['\r', '\n']));
                let mut tab = RepeaterTab::blank(self.repeater_tabs.len() + 1);
                let path = head.split(' ').nth(1).unwrap_or_default();
                let asked = graphql::read_draft(&text).into_iter().next();
                let is_graphql = asked.is_some();
                tab.name = match asked.map(|part| part.operation) {
                    Some(asked) if !asked.name.is_empty() => asked.name,
                    _ => repeater::tab_name(path, &request.target.host),
                };
                tab.origin = request.entry.map(|id| (id, text.clone()));
                tab.origin_body.clone_from(&request.draft.binary_body);
                tab.target_host = request.target.host;
                tab.target_port = request.target.port;
                tab.is_tls = request.target.is_tls;
                tab.draft = Draft {
                    text,
                    ..request.draft
                };
                if is_graphql {
                    tab.view = MessageView::GraphQl;
                } else if grpc::can_edit(&tab.draft) {
                    tab.view = MessageView::Grpc;
                }
                self.repeater_tabs.push(tab);
                self.active_repeater_tab = self.repeater_tabs.len() - 1;
                self.active_tab = Tab::Repeater;
            }
            Tool::Intruder => {
                self.intruder.target_url = request.target.url();
                self.intruder.template = request.draft;
                self.active_tab = Tab::Intruder;
            }
            Tool::Session => {
                let step = Step::new(request.target, request.draft, request.answer);
                self.sessions.add_step(step);
                self.active_tab = Tab::Sessions;
            }
            Tool::Access => {
                self.access
                    .add(request.target, request.draft, request.answer);
                self.sessions.part = SessionsPart::Access;
                self.active_tab = Tab::Sessions;
            }
            Tool::Scanner => {
                self.scanner.probe.choose(request);
                self.scanner.part = scanner::Part::Request;
                self.active_tab = Tab::Scanner;
            }
        }
    }

    fn request_of(&self, id: u32) -> Option<OutgoingRequest> {
        let entry = self.history.entries.iter().find(|e| e.id == id)?;
        Some(OutgoingRequest {
            target: Target::from_url(&entry.url)?,
            draft: Draft::new(&entry.request_head(), &entry.request_body),
            entry: Some(id),
            // Without the names that messages of gRPC may have by now, as these
            // change with the files that are open.
            answer: (entry.status_code > 0)
                .then(|| message_text(&entry.response_headers, &entry.response_body)),
        })
    }

    fn open_entry_in(&mut self, id: u32, tool: Tool) {
        if let Some(request) = self.request_of(id) {
            self.open_in(tool, request);
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        const DIGITS: [Key; 10] = [
            Key::Num1,
            Key::Num2,
            Key::Num3,
            Key::Num4,
            Key::Num5,
            Key::Num6,
            Key::Num7,
            Key::Num8,
            Key::Num9,
            Key::Num0,
        ];
        for (key, tab) in DIGITS.into_iter().zip(shell::shortcut_tabs()) {
            if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, key)) {
                self.active_tab = tab;
            }
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::B)) {
            self.settings.sidebar_collapsed = !self.settings.sidebar_collapsed;
        }
    }
}

impl App for AJProxyApp {
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.close();
    }

    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        let system = frame.info().system_theme;
        self.system_is_dark = system == Some(eframe::Theme::Dark);
        self.update_window(ctx);
    }
}

impl AJProxyApp {
    /// Everything that happens in a frame.
    pub fn update_window(&mut self, ctx: &egui::Context) {
        // Other threads wake the UI. This only catches what has no event, such
        // as a listener that stopped.
        ctx.request_repaint_after(Duration::from_secs(1));
        self.follow_keep_traffic(ctx);
        if self.saved_at.elapsed() > Duration::from_secs(2) {
            if let Err(error) = self.save() {
                toast_error(ctx, format!("Could not save the settings: {error}"));
            }
        }
        self.show(ctx);
    }

    fn finish_saving(&mut self) -> std::io::Result<()> {
        self.settings_file.finish()?;
        self.workspace_file.finish()?;
        self.apis_file.finish()
    }

    /// Saves settings and tabs, and waits for it.
    fn save_all(&mut self) -> std::io::Result<()> {
        // A writing that still runs may have older settings.
        self.finish_saving()?;
        self.save()?;
        self.finish_saving()
    }

    /// Saves everything before the program ends.
    pub fn close(&mut self) {
        // Files that somebody wants to be gone must not stay.
        self.finish_switching(&egui::Context::default());
        if let Err(error) = self.save_all() {
            crate::problems::tell("The settings could not be saved", error);
        }
        history::stop_archives(false);
    }

    /// Draws the window.
    pub fn show(&mut self, ctx: &egui::Context) {
        crate::theme::follow(ctx, self.settings.appearance, self.system_is_dark);
        crate::lang::choose(self.settings.language);
        self.sync_live_traffic();
        apis::receive(ctx, &mut self.apis);
        crawl::follow(ctx, &mut self.crawl, &self.settings.scope);
        probe::follow(ctx, &mut self.scanner.probe, &self.settings.scope);
        self.handle_shortcuts(ctx);
        CentralPanel::default()
            .frame(Frame::none().fill(pal().bg))
            .show(ctx, |ui| self.window(ui));
        show_toasts(ctx);
    }

    fn window(&mut self, ui: &mut egui::Ui) {
        let held = holding::REQUESTS.len();
        let held_frames = holding::FRAMES.len();
        let window = ui.max_rect();
        let narrow = &mut self.settings.sidebar_collapsed;
        let width = if *narrow {
            shell::NARROW_RAIL
        } else {
            shell::RAIL
        };
        let (rail, rest) = window.split_left_right_at_x(window.left() + width);
        let (top, rest) = rest.split_top_bottom_at_y(rest.top() + shell::TOP);
        shell::rail(ui, rail, &mut self.active_tab, narrow, held, held_frames);
        let action = shell::top_bar(
            ui,
            top,
            self.active_tab,
            &mut self.intercept_state,
            &mut self.settings,
            &self.history.entries,
            held,
        );
        if let Some(tab) = action.go_to {
            self.active_tab = tab;
        }
        // Ticked on the page that the browser begins with.
        if self.active_tab == Tab::Traffic {
            landing::note(landing::Step::SeeHistory);
        }
        if self.intercept_state.enabled {
            landing::note(landing::Step::Intercept);
        }
        if let Some(name) = action.open_project {
            self.open_project(ui.ctx(), &name);
        }
        let gap = pal().gap;
        let main = Rect::from_min_max(rest.min, rest.max - egui::vec2(gap, gap));
        kit::place(ui, main.expand2(egui::vec2(gap, gap)), "page", |ui| {
            self.page(ui, main)
        });
    }

    fn page(&mut self, ui: &mut egui::Ui, rect: Rect) {
        match self.active_tab {
            Tab::Dashboard => self.dashboard(ui, rect),
            Tab::Traffic => self.traffic(ui, rect),
            Tab::Intercept => {
                let noise = self.history.entries.len() - self.visible.len();
                let state = &mut self.intercept_state;
                let handoff = intercept::render(ui, rect, state, &mut self.settings, noise);
                if let Some((tool, request)) = handoff {
                    self.open_in(tool, request);
                }
            }
            Tab::TargetMap => self.target_map(ui, rect),
            Tab::Scanner => {
                let entries = &self.history.entries;
                let settings = &mut self.settings;
                match scanner::render(ui, rect, &mut self.scanner, settings, entries) {
                    Some(scanner::Action::Show(id)) => self.show_entry(id),
                    Some(scanner::Action::SendTo(id, tool)) => self.open_entry_in(id, tool),
                    Some(scanner::Action::Open(tool, request)) => self.open_in(tool, request),
                    None => {}
                }
            }
            Tab::Repeater => {
                let tabs = &mut self.repeater_tabs;
                let active = &mut self.active_repeater_tab;
                let scope = &self.settings.scope;
                let request = repeater::render(ui, rect, tabs, active, scope);
                match request {
                    Some(repeater::Wish::Open(tool, request)) => self.open_in(tool, request),
                    Some(repeater::Wish::AskGrpc(request)) => {
                        apis::ask(ui.ctx(), &mut self.apis, request);
                    }
                    Some(repeater::Wish::Describe(text, from)) => {
                        apis::open(ui.ctx(), &mut self.apis, text, Some(from));
                        self.target_map.part = target_map::Part::Apis;
                        self.active_tab = Tab::TargetMap;
                    }
                    None => {}
                }
            }
            Tab::Intruder => {
                let request = intruder::render(ui, rect, &mut self.intruder, &self.settings.scope);
                if let Some(request) = request {
                    self.open_in(Tool::Repeater, request);
                }
            }
            Tab::Sessions if self.sessions.part == SessionsPart::Access => {
                let sessions = &mut self.sessions;
                let scope = &self.settings.scope;
                let request =
                    access::render(ui, rect, sessions, &mut self.access, &self.visible, scope);
                if let Some((tool, request)) = request {
                    self.open_in(tool, request);
                }
            }
            Tab::Sessions => {
                sessions::render(ui, rect, &mut self.sessions, &self.history.entries);
            }
            Tab::Decoder => decoder::render(ui, rect, &mut self.decoder_state, &self.visible),
            Tab::Comparer => comparer::render(ui, rect, &mut self.comparer_state, &self.visible),
            Tab::Extensions => {
                let enabled = &mut self.settings.enabled_extensions;
                let shown = extensions::render(ui, rect, &mut self.extensions, enabled);
                if let Some(id) = shown {
                    self.show_entry(id);
                }
            }
            Tab::Settings => {
                let project = settings::render(ui, rect, &mut self.settings, self.hidden);
                if let Some(name) = project {
                    self.open_project(ui.ctx(), &name);
                }
            }
            Tab::WebSockets => websocket::render(
                ui,
                rect,
                &mut self.ws_sub_tab,
                &mut self.ws_history_state,
                &mut self.ws_intercept_state,
                &mut self.ws_repeater_tabs,
                &mut self.active_ws_repeater_tab,
                &self.ws_connections,
                &self.ws_frames,
                &self.settings.scope,
            ),
        }
    }

    fn dashboard(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let issues = &self.scanner.issues;
        let made_from = (self.visible_version, issues.version);
        if self.stats.1 != made_from {
            self.stats = (Stats::new(&self.visible, &issues.list), made_from);
        }
        let action = dashboard::render(ui, rect, &self.visible, &self.stats.0, &self.settings);
        let Some(action) = action else {
            return;
        };
        let filter = &mut self.filter_state;
        let mut fresh = FilterState::default();
        match action {
            dashboard::Action::Open(tab) => {
                self.active_tab = tab;
                return;
            }
            dashboard::Action::OpenFile => {
                traffic::export::open(ui.ctx(), &mut self.marks);
                return;
            }
            dashboard::Action::History => {}
            dashboard::Action::Time(from, to) => fresh.time = Some((from, to)),
            dashboard::Action::Host(host, class) => {
                fresh
                    .host_filters
                    .extend((!host.is_empty()).then_some(host));
                let class = class.map(|class| [2, 3, 4, 5, 0][class]);
                fresh.status_classes.extend(class);
            }
            dashboard::Action::Entries(name, entries) => fresh.only = Some((name, entries)),
            dashboard::Action::Entry(id) => self.selected_entry = Some(id),
        }
        *filter = fresh;
        self.active_tab = Tab::Traffic;
    }

    fn traffic(&mut self, ui: &mut egui::Ui, rect: Rect) {
        self.filter_state.scope.clone_from(&self.settings.scope);
        let data = traffic::View {
            entries: &self.visible,
            version: self.visible_version,
            hidden_as_noise: self.history.entries.len() - self.visible.len(),
            older_removed: self.history.dropped,
        };
        let action = traffic::render(
            ui,
            rect,
            &data,
            &mut self.marks,
            &mut self.selected_entry,
            &mut self.filter_state,
            &mut self.detail_view,
        );
        if action.clear_history {
            self.selected_entry = None;
            self.filter_state.time = None;
            self.filter_state.only = None;
            self.marks.clear();
            history::clear_captured_entries();
        }
        if action.open_file {
            traffic::export::open(ui.ctx(), &mut self.marks);
        }
        if let Some(id) = action.open_api {
            if let Some(entry) = self.history.entries.iter().find(|e| e.id == id) {
                let (text, from) = (entry.response_body.clone(), Some(entry.url.clone()));
                apis::open(ui.ctx(), &mut self.apis, text, from);
                self.target_map.part = target_map::Part::Apis;
                self.active_tab = Tab::TargetMap;
            }
        }
        if action.open_settings {
            self.active_tab = Tab::Settings;
        }
        if let Some(id) = action.compare {
            self.compare(id);
        }
        if let Some((id, tool)) = action.send_to {
            self.open_entry_in(id, tool);
        }
    }

    fn target_map(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let (map, entries) = (&mut self.target_map, &self.visible);
        let scope = &mut self.settings.scope;
        let traffic = target_map::Traffic {
            entries,
            connections: &self.ws_connections,
            frames: &self.ws_frames.entries,
            version: (self.visible_version << 32) ^ self.ws_frames.version,
        };
        let (apis, crawl) = (&mut self.apis, &mut self.crawl);
        let sessions = &self.sessions.list;
        match target_map::render(ui, rect, map, &traffic, scope, apis, crawl, sessions) {
            Some(target_map::Action::Show(id)) => self.show_entry(id),
            Some(target_map::Action::Open(tool, requests)) => {
                for request in requests {
                    let asked = graphql::read_draft(&request.draft.text);
                    let kind = asked.first().and_then(|part| part.operation.kind);
                    if tool == Tool::Repeater && kind == Some(graphql::Kind::Subscription) {
                        self.ask_over_socket(&request);
                    } else {
                        self.open_in(tool, request);
                    }
                }
            }
            Some(target_map::Action::ShowMessage(id)) => {
                let frames = &self.ws_frames.entries;
                let Some(frame) = frames.iter().find(|frame| frame.id == id) else {
                    return;
                };
                self.ws_history_state.search_query.clear();
                self.ws_history_state.filter_opcode = None;
                self.ws_history_state.selected_connection_id = Some(frame.connection_id);
                self.ws_history_state.selected_frame_id = Some(id);
                self.ws_sub_tab = WsSubTab::History;
                self.active_tab = Tab::WebSockets;
            }
            Some(target_map::Action::OpenMessage(id)) => {
                let frames = &self.ws_frames.entries;
                if let Some(tab) = websocket::tab_of(id, &self.ws_connections, frames) {
                    self.open_socket(tab);
                }
            }
            Some(target_map::Action::Requests(name, entries)) => {
                self.filter_state = FilterState {
                    only: Some((name, entries)),
                    ..Default::default()
                };
                self.active_tab = Tab::Traffic;
            }
            Some(target_map::Action::SendTo(id, tool)) => self.open_entry_in(id, tool),
            Some(target_map::Action::Try(id, method)) => {
                if let Some(mut request) = self.request_of(id) {
                    let text = &mut request.draft.text;
                    let end = text.find(' ').unwrap_or(0);
                    text.replace_range(..end, &method);
                    self.open_in(Tool::Repeater, request);
                }
            }
            None => {}
        }
    }

    fn ask_over_socket(&mut self, request: &OutgoingRequest) {
        let (connections, frames) = (&self.ws_connections, &self.ws_frames.entries);
        let tab = websocket::tab_asking(&request.url(), request.body(), connections, frames);
        self.open_socket(tab);
    }

    fn open_socket(&mut self, tab: WsRepeaterTab) {
        self.ws_repeater_tabs.push(tab);
        self.active_ws_repeater_tab = self.ws_repeater_tabs.len() - 1;
        self.ws_sub_tab = WsSubTab::Repeater;
        self.active_tab = Tab::WebSockets;
    }

    fn show_entry(&mut self, id: u32) {
        self.selected_entry = Some(id);
        self.filter_state = FilterState::default();
        self.active_tab = Tab::Traffic;
    }

    /// Puts a response into the free side of the comparer.
    fn compare(&mut self, id: u32) {
        let Some(entry) = self.history.entries.iter().find(|e| e.id == id) else {
            return;
        };
        let state = &mut self.comparer_state;
        let raw = entry.raw_response();
        let text = crate::codec::json::indent_message(&raw).unwrap_or(raw);
        let label = format!("Response {id}");
        if !state.left_text.is_empty() && state.right_text.is_empty() {
            (state.right_text, state.right_label) = (text, label);
            state.is_editing = false;
        } else {
            (state.left_text, state.left_label) = (text, label);
            state.right_text.clear();
        }
        self.active_tab = Tab::Comparer;
    }
}
