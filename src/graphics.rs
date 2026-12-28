//! The GPU context threaded through the UI. Terminal code receives it to
//! create panes and show their frames; only the app and `gpu` use wgpu.
pub(crate) use nfm_line_renderer::{Context, Frame};
