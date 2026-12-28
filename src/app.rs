use eframe::App;
use egui::{self, CentralPanel, Frame, Key, Margin, Modifiers, SidePanel, Stroke, TopBottomPanel};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::capture::Snapshot;
use crate::models::*;
use crate::net::{message::split_text, Draft};
use crate::proxy::filters::is_noise;
use crate::proxy::store::{self, NoiseFilterFlags};
use crate::storage::{self, JsonFile};
use crate::theme::*;
use crate::ui::widgets::{show_toast, toast_error};
use crate::ui::{
    bruteforce, comparer, dashboard, decoder, extensions, intercept, repeater, settings, sidebar,
    sitemap, status_bar, top_bar, traffic, websocket,
};

pub struct AJProxyApp {
    pub active_tab: Tab,
    pub history: Snapshot<HttpEntry>,
    /// The history without noise, for the noise settings next to it.
    pub visible: Vec<Arc<HttpEntry>>,
    pub visible_noise: Option<NoiseFilterFlags>,
    /// Version of the history that the target map shows.
    pub sitemap_version: u64,
    pub selected_entry: Option<u32>,
    pub filter_state: FilterState,
    pub detail_view: traffic::DetailView,
    pub intercept_state: InterceptState,
    pub repeater_tabs: Vec<RepeaterTab>,
    pub active_repeater_tab: usize,
    pub bruteforce_state: BruteForceState,
    pub decoder_state: DecoderState,
    pub comparer_state: ComparerState,
    pub sitemap_nodes: Vec<SiteMapNode>,
    pub sitemap_search: String,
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
    saved_at: Instant,
    /// The setting that was last put into effect.
    kept_traffic: Option<bool>,
    is_saving_traffic: bool,
}

impl AJProxyApp {
    pub fn new(ctx: &egui::Context) -> Self {
        let waker = ctx.clone();
        // Bursts of traffic are shown together.
        store::set_waker(move || waker.request_repaint_after(Duration::from_millis(50)));
        let dir = storage::dir();
        let (settings_file, settings, problem) =
            JsonFile::open::<AppSettings>(dir.join("settings.json"));
        if let Some(problem) = problem {
            toast_error(ctx, format!("The settings could not be read: {problem}"));
        }
        let settings = settings.unwrap_or_default();
        let (workspace_file, workspace, problem) =
            JsonFile::open::<Workspace>(dir.join("workspace.json"));
        if let Some(problem) = problem {
            toast_error(ctx, format!("The open tabs could not be read: {problem}"));
        }
        let mut workspace = workspace.unwrap_or_default();
        if workspace.repeater_tabs.is_empty() {
            workspace.repeater_tabs.push(RepeaterTab::blank(1));
        }
        if workspace.sockets.is_empty() {
            workspace.sockets.push(WsRepeaterTab::default());
        }

        let mut app = Self {
            active_tab: Tab::Dashboard,
            history: Snapshot::default(),
            visible: vec![],
            visible_noise: None,
            sitemap_version: 0,
            selected_entry: None,
            filter_state: FilterState::default(),
            detail_view: traffic::DetailView::default(),
            intercept_state: InterceptState::default(),
            repeater_tabs: workspace.repeater_tabs,
            active_repeater_tab: 0,
            bruteforce_state: workspace.intruder,
            decoder_state: DecoderState::default(),
            comparer_state: ComparerState::default(),
            sitemap_nodes: vec![],
            sitemap_search: String::new(),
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
        };
        store::update_match_rules(app.settings.match_rules.clone());
        store::update_header_injection_rules(app.settings.header_injection_rules.clone());
        if let Ok(mut hosts) = store::WS_SCOPE_HOSTS.lock() {
            hosts.clone_from(&app.settings.ws_scope_hosts);
        }
        app.follow_keep_traffic(ctx);
        crate::proxy::listener::sync_listeners(&app.settings.listeners);
        app
    }

    fn follow_keep_traffic(&mut self, ctx: &egui::Context) {
        if self.kept_traffic == Some(self.settings.keep_traffic) {
            return;
        }
        self.kept_traffic = Some(self.settings.keep_traffic);
        if self.settings.keep_traffic {
            // Fails in a second window, which then only shows its own traffic.
            match store::start_archives(&storage::dir()) {
                Ok(()) => self.is_saving_traffic = true,
                Err(error) => toast_error(ctx, format!("Traffic is not saved: {error}")),
            }
        } else if self.is_saving_traffic {
            store::stop_archives(true);
            self.workspace_file.delete();
            self.is_saving_traffic = false;
        }
    }

    /// Saves settings and open tabs if they changed.
    fn save(&mut self) -> std::io::Result<()> {
        self.saved_at = Instant::now();
        if let Ok(hosts) = store::WS_SCOPE_HOSTS.lock() {
            self.settings.ws_scope_hosts.clone_from(&hosts);
        }
        self.settings_file.save(&self.settings)?;
        if self.is_saving_traffic {
            self.workspace_file.save(&serde_json::json!({
                "repeater_tabs": self.repeater_tabs,
                "sockets": self.ws_repeater_tabs,
                "intruder": self.bruteforce_state,
            }))?;
        }
        Ok(())
    }

    pub fn sync_live_traffic(&mut self) {
        store::update_noise_filter_settings(self.settings.noise_flags());
        store::set_intercept_scope(
            self.settings.intercept_requests,
            self.settings.intercept_responses,
        );
        store::update_passthrough_hosts(&self.settings.passthrough_hosts);

        let noise = self.settings.noise_flags();
        let has_new = store::update_captured_entries(&mut self.history);
        if has_new || self.visible_noise.as_ref() != Some(&noise) {
            let is_visible =
                |e: &&Arc<HttpEntry>| !is_noise(&noise, &e.host, &e.path, &e.content_type);
            self.visible = self
                .history
                .entries
                .iter()
                .filter(is_visible)
                .cloned()
                .collect();
            // Filter results of the previous settings are of no use.
            self.filter_state.shown = Default::default();
            self.visible_noise = Some(noise);
        }
        self.ws_connections = store::get_ws_connections();
        store::update_ws_frames(&mut self.ws_frames);
    }

    /// Groups captured paths by origin, keeping what the user expanded or
    /// scoped out in the previous tree.
    pub fn rebuild_sitemap(&mut self) {
        let mut origins: HashMap<String, HashMap<&str, usize>> = HashMap::new();
        for entry in &self.history.entries {
            let origin = Target::from_url(&entry.url)
                .map(|t| t.url())
                .unwrap_or_else(|| entry.host.clone());
            *origins
                .entry(origin)
                .or_default()
                .entry(entry.path.split('?').next().unwrap_or("/"))
                .or_default() += 1;
        }

        let previous: HashMap<String, SiteMapNode> = self
            .sitemap_nodes
            .drain(..)
            .map(|n| (n.full_path.clone(), n))
            .collect();
        let mut nodes: Vec<SiteMapNode> = origins
            .into_iter()
            .map(|(origin, paths)| {
                let old = previous.get(&origin);
                let out_of_scope: HashSet<&str> = old
                    .iter()
                    .flat_map(|n| n.children.iter().filter(|c| !c.in_scope))
                    .map(|c| c.full_path.as_str())
                    .collect();
                let mut children: Vec<SiteMapNode> = paths
                    .into_iter()
                    .map(|(path, count)| {
                        let full_path = format!("{origin}{path}");
                        let in_scope = !out_of_scope.contains(full_path.as_str());
                        SiteMapNode {
                            name: path.to_string(),
                            full_path,
                            request_count: count,
                            in_scope,
                            expanded: false,
                            children: vec![],
                        }
                    })
                    .collect();
                children.sort_by(|a, b| a.name.cmp(&b.name));
                SiteMapNode {
                    name: origin.clone(),
                    request_count: children.iter().map(|c| c.request_count).sum(),
                    in_scope: old.map_or(true, |n| n.in_scope),
                    expanded: old.map_or(true, |n| n.expanded),
                    full_path: origin,
                    children,
                }
            })
            .collect();
        nodes.sort_by(|a, b| a.name.cmp(&b.name));
        self.sitemap_nodes = nodes;
    }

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
                tab.target_host = request.target.host;
                tab.target_port = request.target.port;
                tab.is_tls = request.target.is_tls;
                tab.draft = Draft {
                    text,
                    ..request.draft
                };
                self.repeater_tabs.push(tab);
                self.active_repeater_tab = self.repeater_tabs.len() - 1;
                self.active_tab = Tab::Repeater;
            }
            Tool::Intruder => {
                self.bruteforce_state.target_url = request.target.url();
                self.bruteforce_state.template = request.draft;
                self.active_tab = Tab::BruteForce;
            }
        }
    }

    fn open_entry_in(&mut self, id: u32, tool: Tool) {
        let request = self
            .history
            .entries
            .iter()
            .find(|e| e.id == id)
            .and_then(|entry| {
                Some(OutgoingRequest {
                    target: Target::from_url(&entry.url)?,
                    draft: Draft::new(&entry.request_head(), &entry.request_body),
                })
            });
        if let Some(request) = request {
            self.open_in(tool, request);
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        const DIGITS: [Key; 9] = [
            Key::Num1,
            Key::Num2,
            Key::Num3,
            Key::Num4,
            Key::Num5,
            Key::Num6,
            Key::Num7,
            Key::Num8,
            Key::Num9,
        ];
        for (key, tab) in DIGITS.into_iter().zip(sidebar::shortcut_tabs()) {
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
        if let Err(error) = self.save() {
            eprintln!("[AJProxy] Could not save the settings: {error}");
        }
        store::stop_archives(false);
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Other threads wake the UI. This only catches what has no event, such
        // as a listener that stopped.
        ctx.request_repaint_after(Duration::from_secs(1));
        self.sync_live_traffic();
        self.handle_shortcuts(ctx);
        self.follow_keep_traffic(ctx);
        if self.saved_at.elapsed() > Duration::from_secs(2) {
            if let Err(error) = self.save() {
                toast_error(ctx, format!("Could not save the settings: {error}"));
            }
        }

        let paused = store::pending_intercept_count();
        let paused_frames = store::pending_ws_frame_count();

        SidePanel::left("sidebar")
            .resizable(false)
            .exact_width(if self.settings.sidebar_collapsed {
                56.0
            } else {
                204.0
            })
            .frame(
                Frame::none()
                    .fill(BG_SURFACE)
                    .inner_margin(Margin::symmetric(8.0, 10.0)),
            )
            .show(ctx, |ui| {
                sidebar::render(
                    ui,
                    &mut self.active_tab,
                    &mut self.settings.sidebar_collapsed,
                    paused,
                    paused_frames,
                );
            });

        TopBottomPanel::top("top_bar")
            .exact_height(52.0)
            .frame(
                Frame::none()
                    .fill(BG_BASE)
                    .inner_margin(Margin::symmetric(16.0, 0.0)),
            )
            .show(ctx, |ui| {
                top_bar::render(
                    ui,
                    self.active_tab,
                    &mut self.intercept_state,
                    &self.settings,
                );
            });

        TopBottomPanel::bottom("status_bar")
            .exact_height(28.0)
            .frame(
                Frame::none()
                    .fill(BG_SURFACE)
                    .stroke(Stroke::NONE)
                    .inner_margin(Margin::symmetric(12.0, 0.0)),
            )
            .show(ctx, |ui| {
                let open_sockets = self
                    .ws_connections
                    .iter()
                    .filter(|c| c.status.starts_with("Active"))
                    .count();
                status_bar::render(
                    ui,
                    &self.settings,
                    &self.history,
                    self.visible.len(),
                    paused,
                    open_sockets,
                );
            });

        CentralPanel::default()
            .frame(Frame::none().fill(BG_BASE).inner_margin(Margin::same(12.0)))
            .show(ctx, |ui| match self.active_tab {
                Tab::Dashboard => {
                    if let Some(tab) = dashboard::render(ui, &self.visible, &self.settings) {
                        self.active_tab = tab;
                    }
                }
                Tab::Traffic => {
                    let hidden = self.history.entries.len() - self.visible.len();
                    let action = traffic::render(
                        ui,
                        &self.visible,
                        self.history.version,
                        hidden,
                        &mut self.selected_entry,
                        &mut self.filter_state,
                        &mut self.detail_view,
                    );
                    if action.clear_history {
                        self.selected_entry = None;
                        store::clear_captured_entries();
                    }
                    if let Some((id, tool)) = action.send_to {
                        self.open_entry_in(id, tool);
                    }
                }
                Tab::Intercept => {
                    let action =
                        intercept::render(ui, &mut self.intercept_state, &mut self.settings);
                    if let Some((tool, request)) = action {
                        self.open_in(tool, request);
                    }
                }
                Tab::WebSockets => websocket::render(
                    ui,
                    &mut self.ws_sub_tab,
                    &mut self.ws_history_state,
                    &mut self.ws_intercept_state,
                    &mut self.ws_repeater_tabs,
                    &mut self.active_ws_repeater_tab,
                    &self.ws_connections,
                    &self.ws_frames,
                ),
                Tab::Repeater => {
                    let action = repeater::render(
                        ui,
                        &mut self.repeater_tabs,
                        &mut self.active_repeater_tab,
                    );
                    if let Some(request) = action {
                        self.open_in(Tool::Intruder, request);
                    }
                }
                Tab::BruteForce => bruteforce::render(ui, &mut self.bruteforce_state),
                Tab::Decoder => decoder::render(ui, &mut self.decoder_state),
                Tab::Comparer => comparer::render(ui, &mut self.comparer_state),
                Tab::SiteMap => {
                    if self.sitemap_version != self.history.version {
                        self.sitemap_version = self.history.version;
                        self.rebuild_sitemap();
                    }
                    sitemap::render(ui, &mut self.sitemap_nodes, &mut self.sitemap_search)
                }
                Tab::Modules => {
                    let enabled = &mut self.settings.enabled_extensions;
                    let shown = extensions::render(ui, &mut self.extensions, enabled);
                    if shown.is_some() {
                        self.selected_entry = shown;
                        self.active_tab = Tab::Traffic;
                    }
                }
                Tab::Settings => settings::render(ui, &mut self.settings),
            });

        show_toast(ctx);
    }
}
