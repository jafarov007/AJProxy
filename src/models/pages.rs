//! The pages of the window.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Dashboard,
    Traffic,
    WebSockets,
    Intercept,
    Repeater,
    Intruder,
    Decoder,
    Comparer,
    TargetMap,
    Extensions,
    Settings,
}
