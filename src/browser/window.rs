//! A simple browser window that uses the web view of the operating system.
//! It is a process of its own, as it needs its own event loop.

use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::{Window, WindowBuilder};
#[cfg(not(target_os = "windows"))]
use wry::ProxyConfig;
use wry::{ProxyEndpoint, WebContext, WebView, WebViewBuilder};

use super::Proxy;

/// Only returns if the window could not be opened.
pub fn run(proxy: &Proxy, url: &str) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    gtk::init().map_err(|e| e.to_string())?;

    let event_loop = EventLoopBuilder::new().build();
    let window = WindowBuilder::new()
        .with_title(format!("AJProxy browser ({})", proxy.authority()))
        .with_inner_size(LogicalSize::new(1180.0, 790.0))
        .build(&event_loop)
        .map_err(|e| e.to_string())?;
    let profile = crate::storage::dir().join(format!("webview_profile_{}", proxy.port));
    let mut context = WebContext::new(Some(profile));
    let web_view = web_view(&window, &mut context, proxy).map_err(|e| e.to_string())?;
    web_view.load_url(url).map_err(|e| e.to_string())?;

    event_loop.run(move |event, _, control_flow| {
        // The web view lives as long as the window.
        let _ = (&window, &web_view, &context);
        *control_flow = ControlFlow::Wait;
        if let Event::WindowEvent {
            event: WindowEvent::CloseRequested,
            ..
        } = event
        {
            *control_flow = ControlFlow::Exit;
        }
    })
}

fn web_view(window: &Window, context: &mut WebContext, proxy: &Proxy) -> wry::Result<WebView> {
    let endpoint = ProxyEndpoint {
        host: proxy.host.clone(),
        port: proxy.port.to_string(),
    };

    #[cfg(target_os = "linux")]
    {
        use tao::platform::unix::WindowExtUnix;
        use webkit2gtk::{TLSErrorsPolicy, WebContextExt, WebViewExt};
        use wry::{WebViewBuilderExtUnix, WebViewExtUnix};

        let container = window.default_vbox().ok_or(wry::Error::InitScriptError)?;
        let web_view = WebViewBuilder::new_gtk(container)
            .with_web_context(context)
            .with_proxy_config(ProxyConfig::Http(endpoint))
            .build()?;
        // WebKit cannot trust an extra CA, only accept all certificates. This
        // window only ever talks to AJProxy.
        if let Some(context) = web_view.webview().context() {
            #[allow(deprecated)]
            context.set_tls_errors_policy(TLSErrorsPolicy::Ignore);
        }
        Ok(web_view)
    }

    #[cfg(target_os = "windows")]
    {
        use wry::WebViewBuilderExtWindows;
        // These replace the arguments of wry, including its proxy setting.
        let _ = endpoint;
        let args = super::chrome_args(proxy, std::path::Path::new(""), "")
            .unwrap_or_default()
            .into_iter()
            .filter(|arg| arg.starts_with("--") && !arg.starts_with("--user-data-dir"))
            .collect::<Vec<_>>()
            .join(" ");
        WebViewBuilder::new(window)
            .with_web_context(context)
            .with_additional_browser_args(args)
            .build()
    }

    #[cfg(target_os = "macos")]
    WebViewBuilder::new(window)
        .with_web_context(context)
        .with_proxy_config(ProxyConfig::Http(endpoint))
        .build()
}
